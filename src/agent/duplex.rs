//! A call with a model that listens and talks at the same time (WealthyV, or
//! any server that speaks the GPT Live protocol).
//!
//! Such a model has no turns. It decides itself when to speak, when to stop
//! because the user cut in, and whether interrupted work goes on; each tool
//! call comes alone, and nothing marks an end. So nothing here waits for one:
//!
//! - ears and mouth (`Voice`, a thread of its own) carry sound, pictures and
//!   words both ways and never wait for an action;
//! - hands (the agent's thread) do the calls one after another and answer each
//!   with what happened and the screen after it;
//! - one call is a whole list of moves (`hand.rs`), so the model is asked once
//!   for what would else be ten rounds;
//! - the microphone stays on until the user turns it off: a session that ends
//!   by itself is opened again;
//! - `Talk` is what the two share: stop, wait, and the user's OK.
//!
//! Models that take turns (Gemini, OpenAI) are in `live.rs`, untouched by this.

use super::live::{self, Reclick, ScrollRun, StuckClicks};
use super::{Agent, AgentCmd};
use crate::config::{Config, CoordinateSpace};
use crate::control::Controller;
use crate::i18n::{tr, trf};
use crate::intent::Intent;
use crate::llm::{ToolCall, ToolSpec};
use crate::realtime::player::Player;
use crate::realtime::{self, Input, Output};
use crate::shared::{Caption, FeedKind, Shared, Status};
use crossbeam_channel::{Receiver, Sender, select, tick};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};

/// A session opened by typing stays this long after the work, so a follow-up
/// still knows what was done. It holds a place on the server, so not longer.
const TYPED_KEEP: Duration = Duration::from_secs(90);
/// An OK is for what was asked just now.
const OK_LASTS: Duration = Duration::from_secs(120);
/// Without a sound or a call for this long after the last step, the work is over.
const DONE_AFTER: Duration = Duration::from_secs(6);
/// How long an owed answer is waited for before it is asked for again. A busy
/// server may take minutes; asking early would only make it start over.
const LOST_AFTER: Duration = Duration::from_secs(300);
/// The user is told that it is still being waited for.
const SAY_WAITING: Duration = Duration::from_secs(20);
/// The screen isn't sent while nothing is said or done for this long.
const EYES_REST: Duration = Duration::from_secs(30);
/// Waits before a session that ended by itself is opened again.
const AGAIN: [u64; 5] = [1, 2, 5, 15, 30];

/// How the session ended.
enum End {
    HungUp,
    /// Another conversation was opened.
    Left(AgentCmd),
    /// It can't work until the user changes something.
    Refused(String),
    Failed(String),
}

/// What the ears hand to the hands.
enum Job {
    Call(ToolCall, u64),
    /// Words for the transcript file.
    Log(&'static str, String),
    /// The user asked for something new.
    Asked(String),
    /// A fresh session: the model has forgotten the conversation.
    Restarted,
    Closed(Option<String>),
}

/// An action that waits for the user's OK.
struct Held {
    what: String,
    at: Instant,
    ok: bool,
}

/// What ears, mouth and hands share.
pub(super) struct Talk {
    /// Stopped: nothing is done until the user asks for something.
    halted: AtomicBool,
    /// Stopped by a button: the model doesn't know, so it isn't heard either.
    hushed: AtomicBool,
    /// "Wait": calls stay in line.
    paused: AtomicBool,
    /// Calls from before the user's last change of mind are not done.
    round: std::sync::atomic::AtomicU64,
    held: Mutex<Option<Held>>,
    /// The server said that it gave up on an answer.
    lost: AtomicBool,
    /// The last sound or word of the model, or a call.
    alive: Mutex<Instant>,
    /// The capture time of the newest picture that was sent.
    shown: Mutex<Instant>,
}

/// What the user's words did.
#[derive(Debug, PartialEq)]
enum Heard {
    Command(Intent),
    /// Something for the model alone.
    Request,
}

impl Talk {
    fn new(shown: Instant) -> Self {
        Self {
            halted: AtomicBool::new(false),
            hushed: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            lost: AtomicBool::new(false),
            round: Default::default(),
            held: Mutex::new(None),
            alive: Mutex::new(Instant::now()),
            shown: Mutex::new(shown),
        }
    }

    /// The user said or typed `text`. The model hears it as well; this is
    /// what must not depend on what the model makes of it.
    fn words(&self, text: &str) -> Heard {
        let asking = self.held.lock().as_ref().is_some_and(|h| !h.ok);
        let paused = self.paused.load(SeqCst);
        match crate::intent::classify(text, asking, paused) {
            Some(i) => {
                match i {
                    Intent::Stop => self.stop(),
                    Intent::Pause => self.paused.store(true, SeqCst),
                    Intent::Resume => self.paused.store(false, SeqCst),
                    Intent::Yes => self.answer(true),
                    Intent::No => self.answer(false),
                }
                Heard::Command(i)
            }
            None => {
                // An OK has to be plain. Anything else is about something else.
                *self.held.lock() = None;
                self.hushed.store(false, SeqCst);
                self.halted.store(false, SeqCst);
                // Told to wait, and now to do something else: what was in
                // line belongs to the old request.
                if self.paused.swap(false, SeqCst) {
                    self.round.fetch_add(1, SeqCst);
                }
                Heard::Request
            }
        }
    }

    fn stop(&self) {
        self.halted.store(true, SeqCst);
        self.paused.store(false, SeqCst);
        *self.held.lock() = None;
    }

    fn answer(&self, ok: bool) {
        let mut held = self.held.lock();
        match (ok, held.as_mut()) {
            (true, Some(h)) => (h.ok, h.at) = (true, Instant::now()),
            _ => *held = None,
        }
    }

    /// Whether the user has agreed to `what`. If not, it is what they are
    /// asked about now. Only their own words or button set the answer: the
    /// model can ask again, but not agree for them.
    pub(super) fn may(&self, what: &str) -> bool {
        let mut held = self.held.lock();
        if held.as_ref().is_some_and(|h| h.ok && h.what == what && h.at.elapsed() < OK_LASTS) {
            *held = None;
            return true;
        }
        *held = Some(Held { what: what.to_string(), at: Instant::now(), ok: false });
        false
    }

    pub(super) fn is_halted(&self) -> bool {
        self.halted.load(SeqCst)
    }
    pub(super) fn is_paused(&self) -> bool {
        self.paused.load(SeqCst)
    }
    /// A picture taken then has been sent.
    pub(super) fn showed(&self, captured: Instant) {
        *self.shown.lock() = captured;
    }

    fn touch(&self) {
        *self.alive.lock() = Instant::now();
    }

    /// Why a call from `round` is not to be done, if it isn't.
    fn refuses(&self, round: u64) -> Option<&'static str> {
        if self.halted.load(SeqCst) {
            return Some("not done: the user said stop. Do nothing more until they ask for something.");
        }
        (round < self.round.load(SeqCst))
            .then_some("not done: the user has asked for something else since. Do that instead.")
    }
}

/// Ears and mouth: everything that must not wait for an action.
struct Voice {
    shared: Arc<Shared>,
    feed: Arc<crate::capture::LiveFeed>,
    talk: Arc<Talk>,
    player: Arc<Mutex<Option<Player>>>,
    to_model: Sender<Input>,
    jobs: Sender<Job>,
    frame_every: Duration,
}

impl Voice {
    fn run(self, from_model: Receiver<Output>, mic: Receiver<(Vec<f32>, u32)>) {
        let ticker = tick(Duration::from_millis(50));
        let (mut user, mut model) = (String::new(), String::new());
        let (mut last_frame, mut looked) = (Instant::now(), Instant::now());
        let mut error = None;
        loop {
            select! {
                recv(mic) -> m => {
                    if let Ok((samples, rate)) = m {
                        let _ = self.to_model.send(Input::Audio(samples, rate));
                    }
                }
                recv(from_model) -> out => match out {
                    Ok(Output::Audio(pcm, rate)) => {
                        self.talk.touch();
                        if self.talk.hushed.load(SeqCst) || self.silent() {
                            continue;
                        }
                        if let Some(p) = self.player.lock().as_ref() {
                            p.play(&pcm, rate);
                            crate::speech::set_live_playing(true);
                        }
                    }
                    // The user cut in: what is in the speaker is out of date.
                    Ok(Output::Interrupted) => self.flush(),
                    Ok(Output::UserTranscript { text, done }) => {
                        if done { user = text } else { user.push_str(&text) }
                        self.shared.ui.lock().live_partial = if done { String::new() } else { user.clone() };
                        if done {
                            self.heard(std::mem::take(&mut user).trim());
                        }
                        self.shared.repaint();
                    }
                    Ok(Output::ModelTranscript { text, done }) => {
                        self.talk.touch();
                        if done { model = text } else {
                            crate::speech::note_live_said(&text);
                            model.push_str(&text);
                        }
                        if done {
                            self.said(std::mem::take(&mut model).trim());
                        }
                    }
                    Ok(Output::ToolCall(call)) => {
                        self.talk.touch();
                        let _ = self.jobs.send(Job::Call(call, self.talk.round.load(SeqCst)));
                    }
                    Ok(Output::Restarted) => {
                        // It has seen no picture yet.
                        let mut shown = self.talk.shown.lock();
                        *shown = shown.checked_sub(Duration::from_secs(3600)).unwrap_or(*shown);
                        drop(shown);
                        let _ = self.jobs.send(Job::Restarted);
                    }
                    Ok(Output::AnswerLost) => self.talk.lost.store(true, SeqCst),
                    Ok(Output::Error(e)) => {
                        let e = crate::redact::redact(&e);
                        log::warn!("call: error {e}");
                        self.shared.push_feed(FeedKind::Error, trf("Live session: {}", &[&e]));
                        error = Some(e);
                    }
                    Ok(Output::Closed) | Err(_) => {
                        let _ = self.jobs.send(Job::Closed(error));
                        return;
                    }
                    // Marks of turns: there are none here.
                    Ok(Output::Ready | Output::TurnComplete | Output::CallsEnd | Output::ContextTrimmed { .. }) => {}
                },
                recv(ticker) -> _ => {
                    if crate::speech::take_live_barge() {
                        self.flush();
                    }
                    let playing = self.player.lock().as_ref().is_some_and(|p| p.is_playing());
                    crate::speech::set_live_playing(playing);
                    // Said nothing, doing nothing: no need to look. A voice
                    // opens the eyes before the sentence is over.
                    let look = self.shared.running.load(SeqCst)
                        || self.shared.user_speaking.load(SeqCst)
                        || crate::phone::on_call()
                        || self.talk.alive.lock().elapsed() < EYES_REST;
                    self.feed.set_active(look);
                    // Between two requests: look where the user is.
                    if look && !self.shared.running.load(SeqCst) && looked.elapsed() > Duration::from_secs(1) {
                        looked = Instant::now();
                        super::hand::follow_front();
                    }
                    if look
                        && last_frame.elapsed() >= self.frame_every
                        && let Some(f) = self.feed.latest()
                    {
                        let mut shown = self.talk.shown.lock();
                        if f.captured > *shown {
                            (*shown, last_frame) = (f.captured, Instant::now());
                            let _ = self.to_model.send(Input::Frame(f.jpeg.to_vec()));
                        }
                    }
                }
            }
        }
    }

    /// Typed work is heard only if replies are read aloud, and not on this
    /// Mac for someone who is at their phone.
    fn silent(&self) -> bool {
        self.shared.typed_call.load(SeqCst)
            && (!self.shared.config.read().voice.speak_replies || crate::phone::hold_reviews())
    }

    fn flush(&self) {
        if let Some(p) = self.player.lock().as_ref() {
            p.flush();
        }
        crate::speech::set_live_playing(false);
    }

    fn heard(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.shared.push_feed(FeedKind::User, text.to_string());
        let _ = self.jobs.send(Job::Log("user", text.to_string()));
        obey(&self.talk, &self.shared, text, &|| self.flush(), &self.jobs);
    }

    fn said(&self, text: &str) {
        if text.is_empty() || self.talk.hushed.load(SeqCst) {
            return;
        }
        self.shared.push_feed(FeedKind::Assistant, text.to_string());
        let _ = self.jobs.send(Job::Log("assistant", text.to_string()));
        let secs = (3.0 + text.chars().count() as f32 / 14.0).min(12.0);
        self.shared.ui.lock().captions.push(Caption {
            text: text.to_string(),
            created: Instant::now(),
            ttl: Duration::from_secs_f32(secs),
        });
        self.shared.repaint();
    }
}

/// Do at once what the user's words ask of the app itself.
fn obey(talk: &Talk, shared: &Shared, text: &str, flush: &dyn Fn(), jobs: &Sender<Job>) {
    match talk.words(text) {
        Heard::Command(i) => {
            log::info!("call: {i:?} from {text:?}");
            match i {
                Intent::Stop => {
                    // Also ends the action that is running.
                    shared.request_stop();
                    flush();
                }
                Intent::Pause => {
                    shared.voice_paused.store(true, SeqCst);
                    shared.set_status(Status::Paused);
                }
                Intent::Resume | Intent::Yes | Intent::No => {
                    shared.voice_paused.store(false, SeqCst);
                    rest(shared);
                }
            }
        }
        Heard::Request => {
            shared.voice_paused.store(false, SeqCst);
            if matches!(shared.status(), Status::Paused | Status::Review(_)) {
                rest(shared);
            }
            let _ = jobs.send(Job::Asked(text.to_string()));
        }
    }
}

/// What is shown between two actions.
fn rest(shared: &Shared) {
    shared.set_status(match (shared.typed_call.load(SeqCst), shared.running.load(SeqCst)) {
        (false, _) => Status::Listening,
        (true, true) => Status::Thinking,
        (true, false) => Status::Idle,
    });
}

/// What the hands remember from one action to the next.
#[derive(Default)]
struct Habits {
    stuck: StuckClicks,
    reclick: Reclick,
    scrolls: ScrollRun,
}

/// The request and what was done for it, for a session that lost its memory.
#[derive(Default)]
struct Memo {
    request: String,
    /// Just asked.
    fresh: bool,
    steps: VecDeque<String>,
}

impl Memo {
    fn asked(&mut self, text: &str) {
        self.request = text.to_string();
        self.fresh = true;
        self.steps.clear();
    }
    fn did(&mut self, step: String) {
        self.steps.push_back(step);
        if self.steps.len() > 8 {
            self.steps.pop_front();
        }
    }
    fn retell(&self) -> Option<String> {
        (!self.request.is_empty()).then(|| {
            let steps: Vec<&str> = self.steps.iter().map(String::as_str).collect();
            format!(
                "(The connection was renewed and what was said before is gone. I had asked: \u{201c}{}\u{201d}. Done so \
                 far: {}. If that isn't finished, go on with it; if it is, just wait for me.)",
                self.request,
                if steps.is_empty() { "nothing".to_string() } else { steps.join("; ") }
            )
        })
    }
}

impl Agent {
    /// A session, opened by the microphone or by typing (the words wait in
    /// `pending`, and no microphone is on).
    pub(super) fn duplex(&mut self) {
        let mut tries = 0;
        loop {
            self.shared.typed_call.store(!self.pending.is_empty(), SeqCst);
            let began = Instant::now();
            let end = self.duplex_call();
            self.talk = None;
            let typed = self.shared.typed_call.swap(false, SeqCst);
            self.pending.clear();
            self.hangup = false;
            self.shared.stop.store(false, SeqCst);
            // The microphone belongs to the user: it is on until they turn it off.
            let mic_on = !typed && (self.shared.ui.lock().listening || crate::phone::on_call());
            match end {
                End::HungUp => return,
                End::Left(cmd) => {
                    match cmd {
                        AgentCmd::OpenSession(path) => self.open_session(&path),
                        _ => self.reset(),
                    }
                    if !mic_on {
                        return;
                    }
                }
                End::Refused(why) => return self.call_dropped(&why),
                End::Failed(why) if mic_on => {
                    log::info!("call: ended on its own: {why}; opening it again");
                    if began.elapsed() > Duration::from_secs(60) {
                        tries = 0;
                    }
                    if tries == 0 {
                        self.shared.push_feed(FeedKind::System, trf("Connection lost ({}). Connecting again; the microphone stays on.", &[&why]));
                    }
                    self.shared.set_status(Status::Thinking);
                    let until = Instant::now() + Duration::from_secs(AGAIN[tries.min(AGAIN.len() - 1)]);
                    tries += 1;
                    while let Ok(cmd) = self.rx.recv_deadline(until) {
                        match cmd {
                            AgentCmd::Live(false) => {
                                self.shared.set_status(Status::Idle);
                                return;
                            }
                            AgentCmd::NewSession => self.reset(),
                            AgentCmd::OpenSession(path) => self.open_session(&path),
                            _ => {}
                        }
                    }
                }
                End::Failed(why) => {
                    log::info!("call: ended on its own: {why}");
                    self.shared.push_feed(FeedKind::Error, trf("The connection to the model ended: {}", &[&why]));
                    return;
                }
            }
        }
    }

    /// The microphone goes off with the call: it would be on for nobody.
    fn call_dropped(&self, why: &str) {
        log::info!("call: ended on its own: {why}");
        let said = tr("The live call ended: {}. The microphone is off; click it to call again.");
        let mut ui = self.shared.ui.lock();
        ui.notices.retain(|n| !n.starts_with(said.split('{').next().unwrap_or(said)));
        ui.notices.push(trf("The live call ended: {}. The microphone is off; click it to call again.", &[&why]));
        ui.mic_off = true;
        drop(ui);
        self.shared.repaint();
    }

    fn duplex_call(&mut self) -> End {
        let cfg = self.cfg();
        let mut rt = cfg.realtime.clone();
        rt.language = Some(language(&cfg));
        if !crate::capture::LiveFeed::screen_access(true) {
            return End::Refused(
                tr("Varvis can't see your screen yet. Turn it on in System Settings → Privacy & \
                    Security → Screen Recording, then reopen Varvis.")
                .into(),
            );
        }
        if self.ctl.is_none() {
            match Controller::new(self.shared.clone()) {
                Ok(c) => self.ctl = Some(c),
                Err(e) => return End::Refused(trf("{}. Grant Accessibility permission and try again.", &[&format!("{e:#}")])),
            }
        }
        super::hand::follow_front();
        self.feed.set_active(true);
        let end = self.duplex_session(&cfg, &rt);
        crate::screens::reset();
        self.feed.set_active(false);
        self.shared.set_status(Status::Idle);
        end
    }

    fn duplex_session(&mut self, cfg: &Config, rt: &crate::config::RealtimeConfig) -> End {
        let first = self.feed.wait_newer_than(Instant::now() - Duration::from_secs(1), Duration::from_secs(3));
        let Some(first) = first else { return End::Failed(tr("No screen frames for the live session.").into()) };
        self.frame_size = (first.width, first.height);
        self.coord_space = CoordinateSpace::Normalized1000;
        self.sync_extensions(cfg);
        let screen = self.ctl.as_ref().map(|c| c.screen_size()).unwrap_or((1440, 900));
        let (system, specs) = setup(cfg, screen);
        self.shared.set_status(Status::Thinking);
        self.converse(rt, &system, &specs, Some(first))
    }

    /// The session itself, from the connection to its end.
    fn converse(
        &mut self,
        rt: &crate::config::RealtimeConfig,
        system: &str,
        specs: &[ToolSpec],
        first: Option<crate::capture::Frame>,
    ) -> End {
        let (tx, from_model) = match realtime::connect(rt, system, specs) {
            Ok(c) => c,
            Err(e) => return End::Failed(live::drop_reason(&format!("{e:#}"))),
        };

        let (mic_tx, mic_rx) = crossbeam_channel::bounded::<(Vec<f32>, u32)>(256);
        let player = Arc::new(Mutex::new(self.speaker(&mic_tx)));
        *self.shared.mic_tap.lock() = Some(mic_tx.clone());
        let talk = Arc::new(Talk::new(first.as_ref().map_or_else(Instant::now, |f| f.captured)));
        self.talk = Some(talk.clone());
        self.shared.live.store(true, SeqCst);
        self.shared.running.store(!self.pending.is_empty(), SeqCst);
        self.shared.agent_acted.store(false, SeqCst);
        self.shared.stop.store(false, SeqCst);
        self.usage.begin();
        log::info!("call: started ({:?})", rt.provider);
        if self.shared.on_call() {
            self.shared.push_feed(FeedKind::System, tr("Live: I can see your screen and hear you."));
        }
        rest(&self.shared);
        let _ = crate::speech::take_live_barge();
        // The screen goes ahead of the first words about it.
        if let Some(f) = &first {
            let _ = tx.send(Input::Frame(f.jpeg.to_vec()));
        }

        let (jobs_tx, jobs) = crossbeam_channel::unbounded();
        let fps = if rt.frames_per_second > 0.0 { rt.frames_per_second.clamp(0.2, 4.0) } else { 1.0 };
        let voice = Voice {
            shared: self.shared.clone(),
            feed: self.feed.clone(),
            talk: talk.clone(),
            player: player.clone(),
            to_model: tx.clone(),
            jobs: jobs_tx.clone(),
            frame_every: Duration::from_secs_f32(1.0 / fps),
        };
        let spawned = std::thread::Builder::new().name("call-voice".into()).spawn(move || voice.run(from_model, mic_rx));
        let end = match spawned {
            Ok(ears) => {
                let end = self.hands(specs, &tx, &jobs, &jobs_tx, &talk, &player, &mic_tx);
                let _ = tx.send(Input::Close);
                *player.lock() = None;
                let _ = ears.join();
                end
            }
            Err(e) => End::Failed(e.to_string()),
        };
        crate::speech::set_live_playing(false);
        crate::speech::set_echo_free(false);
        *self.shared.mic_tap.lock() = None;
        if self.shared.on_call() && matches!(end, End::HungUp) {
            self.shared.push_feed(FeedKind::System, tr("Live session ended."));
        }
        self.shared.live.store(false, SeqCst);
        self.shared.running.store(false, SeqCst);
        self.shared.voice_paused.store(false, SeqCst);
        self.shared.agent_cursor_visible.store(false, SeqCst);
        self.shared.ui.lock().live_partial.clear();
        *self.shared.last_task_end.lock() = Some(Instant::now());
        self.usage.end();
        self.shared.ui.lock().usage_hours_this_week = self.usage.hours_this_week();
        log::info!("call: ended");
        end
    }

    /// What the model speaks through. On a call at this Mac the microphone
    /// comes with it, so the user is heard while the model talks. A phone has
    /// its own, and typed work opens no microphone.
    fn speaker(&self, mic: &Sender<(Vec<f32>, u32)>) -> Option<Player> {
        if cfg!(test) {
            return None;
        }
        let here = !self.shared.typed_call.load(SeqCst) && !crate::phone::on_call();
        let both = here.then(|| Player::with_microphone(mic.clone()));
        if let Some(Err(e)) = &both {
            log::warn!("call: no echo cancellation ({e:#}); the microphone waits while the model talks");
        }
        let both = both.and_then(Result::ok);
        // The phone's browser takes the echo out itself.
        crate::speech::set_echo_free(both.is_some() || crate::phone::on_call());
        both.or_else(|| match Player::new() {
            Ok(p) => Some(p),
            Err(e) => {
                self.shared.push_feed(FeedKind::Error, trf("Speaker: {}", &[&format!("{e:#}")]));
                None
            }
        })
    }

    /// Do the calls one after another until the session ends.
    #[allow(clippy::too_many_arguments)]
    fn hands(
        &mut self,
        specs: &[ToolSpec],
        tx: &Sender<Input>,
        jobs: &Receiver<Job>,
        jobs_tx: &Sender<Job>,
        talk: &Arc<Talk>,
        player: &Arc<Mutex<Option<Player>>>,
        mic: &Sender<(Vec<f32>, u32)>,
    ) -> End {
        let flush = || {
            if let Some(p) = player.lock().as_ref() {
                p.flush();
            }
            crate::speech::set_live_playing(false);
        };
        let mut line: VecDeque<(ToolCall, u64)> = VecDeque::new();
        let mut habits = Habits::default();
        let mut memo = Memo::default();
        let mut asked = Instant::now();
        // The model owes an answer since then: to a result, or to typed words.
        let mut owed: Option<Instant> = None;
        let (mut nudged, mut told_waiting) = (0, false);
        let mut cursor_used: Option<Instant> = None;
        let mut typed: VecDeque<String> = std::mem::take(&mut self.pending).into();
        loop {
            // Typed words: the model reads them as it hears spoken ones.
            while let Some(t) = typed.pop_front() {
                self.shared.push_feed(FeedKind::User, t.clone());
                self.log("user", &t);
                self.shared.running.store(true, SeqCst);
                rest(&self.shared);
                talk.hushed.store(false, SeqCst);
                asked = Instant::now();
                (owed, nudged) = (Some(asked), 0);
                obey(talk, &self.shared, &t, &flush, jobs_tx);
                let _ = tx.send(Input::Text(t));
            }
            // Stop, however it was pressed or said.
            if self.shared.stop_requested() {
                self.shared.stop.store(false, SeqCst);
                log::info!("call: stopped by the user");
                self.shared.voice_paused.store(false, SeqCst);
                talk.stop();
                self.shared.push_feed(FeedKind::System, tr("Stopped."));
                owed = None;
                self.shared.running.store(false, SeqCst);
                rest(&self.shared);
            }
            // "Wait", typed in the bar.
            if self.shared.voice_paused.load(SeqCst) {
                talk.paused.store(true, SeqCst);
            }
            // Calls that are not wanted any more are answered, so the model knows.
            line.retain(|(call, round)| {
                let why = talk.refuses(*round);
                if let Some(why) = why {
                    log::info!("call: {} {why}", call.name);
                    answer(tx, call, why.into());
                }
                why.is_none()
            });
            if !talk.paused.load(SeqCst)
                && let Some((call, _)) = line.pop_front()
            {
                self.shared.running.store(true, SeqCst);
                if matches!(call.name.as_str(), "click" | "move_mouse" | "drag" | "scroll") {
                    self.show_cursor(cursor_used.is_none());
                    cursor_used = Some(Instant::now());
                }
                let output = self.do_call(&call, &mut habits, talk, tx);
                log::info!("call: {} {} -> {}", call.name, call.args, live::clip(&output, 200));
                memo.did(format!("{} {} -> {}", call.name, call.args, live::clip(&output, 80)));
                answer(tx, &call, output);
                talk.touch();
                (owed, nudged) = (Some(Instant::now()), 0);
                // Typed while an action asked for its OK.
                typed.extend(std::mem::take(&mut self.pending));
                if self.hangup {
                    return End::HungUp;
                }
                if !matches!(self.shared.status(), Status::Review(_) | Status::Paused) {
                    rest(&self.shared);
                }
                // Whatever came in meanwhile is looked at first.
                while let Ok(job) = jobs.try_recv() {
                    if let Some(end) = self.take_job(job, specs, &mut line, &mut memo, &mut habits, tx) {
                        return end;
                    }
                }
            }
            let wait = if line.is_empty() || talk.paused.load(SeqCst) { Duration::from_millis(50) } else { Duration::ZERO };
            select! {
                recv(jobs) -> job => {
                    let job = job.unwrap_or(Job::Closed(None));
                    if let Some(end) = self.take_job(job, specs, &mut line, &mut memo, &mut habits, tx) {
                        return end;
                    }
                }
                recv(self.rx) -> cmd => match cmd {
                    Ok(AgentCmd::Message(t) | AgentCmd::Chat(t) | AgentCmd::FromApp(t)) => typed.push_back(t),
                    Ok(AgentCmd::Live(false)) | Err(_) => return End::HungUp,
                    Ok(c @ (AgentCmd::NewSession | AgentCmd::OpenSession(_))) => {
                        return End::Left(c);
                    }
                    // The microphone came on: from here it is a call.
                    Ok(AgentCmd::Live(true)) => {
                        self.shared.typed_call.store(false, SeqCst);
                        let mut p = player.lock();
                        *p = None;
                        *p = self.speaker(mic);
                        drop(p);
                        rest(&self.shared);
                    }
                    Ok(AgentCmd::Stop) => {
                        // A button: the model can't have heard it.
                        talk.hushed.store(true, SeqCst);
                        flush();
                        if !talk.halted.load(SeqCst) {
                            self.shared.request_stop();
                        }
                    }
                    Ok(AgentCmd::Resume) => {
                        talk.paused.store(false, SeqCst);
                        self.shared.voice_paused.store(false, SeqCst);
                        self.shared.takeover.store(false, SeqCst);
                        rest(&self.shared);
                    }
                    // The button says to the model what a voice would.
                    Ok(c @ (AgentCmd::ApproveReview | AgentCmd::CancelReview)) => {
                        let ok = matches!(c, AgentCmd::ApproveReview);
                        talk.answer(ok);
                        rest(&self.shared);
                        let _ = tx.send(Input::Text(tr(if ok { "Yes, do it." } else { "No, don't do that." }).into()));
                        talk.touch();
                    }
                },
                default(wait) => {}
            }
            if cursor_used.is_some_and(|t| t.elapsed() > Duration::from_secs(3)) {
                cursor_used = None;
                self.shared.agent_cursor_visible.store(false, SeqCst);
                self.shared.repaint();
            }
            if !line.is_empty() || talk.paused.load(SeqCst) {
                continue;
            }
            let alive = *talk.alive.lock();
            // It heard us: nothing is owed. An answer that got lost on the
            // server is asked for again, and the user sees that it was.
            if owed.is_some_and(|o| alive > o + Duration::from_millis(50)) {
                (owed, told_waiting) = (None, false);
            }
            if !told_waiting && owed.is_some_and(|o| o.elapsed() > SAY_WAITING) {
                told_waiting = true;
                self.shared.push_feed(FeedKind::System, tr("The model is slow to answer; still waiting."));
            }
            if memo.fresh {
                (memo.fresh, nudged) = (false, 0);
            }
            // Lost for sure when the server says so, else after a long silence.
            let lost = talk.lost.swap(false, SeqCst) || owed.is_some_and(|o| o.elapsed() > LOST_AFTER);
            if lost && !talk.halted.load(SeqCst) {
                if nudged < 2 {
                    nudged += 1;
                    owed = Some(Instant::now());
                    log::warn!("call: the answer was lost; asking again ({nudged})");
                    self.shared.push_feed(FeedKind::System, tr("The model stopped answering; asking it to go on."));
                    let _ = tx.send(Input::Text(GO_ON.into()));
                } else {
                    owed = None;
                    self.shared.push_feed(FeedKind::Error, tr("The model doesn't answer. Say it again in a moment."));
                }
            }
            let quiet = alive.max(asked).elapsed();
            if self.shared.running.load(SeqCst) {
                if owed.is_none() && quiet > DONE_AFTER {
                    self.shared.running.store(false, SeqCst);
                    *self.shared.last_task_end.lock() = Some(Instant::now());
                    if !matches!(self.shared.status(), Status::Review(_)) {
                        rest(&self.shared);
                    }
                }
            } else if self.shared.typed_call.load(SeqCst) && quiet > TYPED_KEEP {
                // Nobody hangs up a session that was opened by typing.
                return End::HungUp;
            }
        }
    }

    fn take_job(
        &mut self,
        job: Job,
        specs: &[ToolSpec],
        line: &mut VecDeque<(ToolCall, u64)>,
        memo: &mut Memo,
        habits: &mut Habits,
        tx: &Sender<Input>,
    ) -> Option<End> {
        match job {
            Job::Call(mut call, round) => {
                call.args = crate::tools::fit(call.args, specs.iter().find(|s| s.name == call.name));
                line.push_back((call, round));
            }
            Job::Log(role, text) => self.log(role, &text),
            Job::Asked(text) => {
                self.repeats.user_asked(&text);
                // A new request is about where the user is now; a remark while
                // it works is not one.
                if !self.shared.running.load(SeqCst) {
                    self.works_in = None;
                }
                *self.shared.request.lock() = text.clone();
                habits.reclick = Reclick::default();
                memo.asked(&text);
            }
            Job::Restarted => {
                // Calls of the old session have nobody waiting for them.
                line.clear();
                let working = self.shared.running.load(SeqCst);
                match memo.retell().filter(|_| working) {
                    Some(text) => {
                        self.shared.push_feed(FeedKind::System, tr("Live call reconnected; carrying on."));
                        let _ = tx.send(Input::Text(text));
                    }
                    None => log::info!("call: the connection was renewed"),
                }
            }
            Job::Closed(why) => {
                return Some(End::Failed(why.map_or_else(|| tr("the connection closed").into(), |e| live::drop_reason(&e))));
            }
        }
        None
    }

    fn show_cursor(&self, from_users: bool) {
        if from_users
            && let Some(c) = &self.ctl
        {
            // Glide from where the user's pointer is.
            let (x, y) = c.cursor();
            self.shared.set_agent_pos(x, y);
        }
        self.shared.agent_cursor_visible.store(true, SeqCst);
    }

    /// One call, and what to tell the model about it.
    fn do_call(&mut self, call: &ToolCall, habits: &mut Habits, talk: &Talk, tx: &Sender<Input>) -> String {
        use crate::tools::Action;
        #[cfg(test)]
        if let Some(act) = tests::ACT.get() {
            return act(call, talk);
        }
        let text = |k: &str| call.args.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let target = text("target");
        if call.name == super::hand::TOOL {
            return self.hand(call, talk, tx);
        }
        self.shared.takeover.store(false, SeqCst);
        let action = crate::tools::parse(call).ok().map(|p| p.action);
        let acts = action.as_ref().is_some_and(|a| a.is_input());
        let click = match &action {
            Some(Action::Click { at: Some(p), .. }) => Some(*p),
            _ => None,
        };
        let opens = matches!(
            action,
            Some(Action::OpenApp { .. } | Action::OpenUrl { .. } | Action::ComposeEmail { .. } | Action::BlenderScript { .. } | Action::QuitApp { .. })
        );
        if let Some(held) = habits.scrolls.check(&call.name, Instant::now()) {
            return held;
        }
        if let Some(p) = click {
            // The same click right after one that worked would undo a toggle.
            if let Some(held) = habits.reclick.check(&target, p, Instant::now()) {
                return held;
            }
            if habits.stuck.refuses(p) {
                return "refused: the last two clicks here didn't change the screen, so this spot is wrong. Look at the \
                        newest picture, find the exact element, and click a different spot or use a keyboard shortcut."
                    .into();
            }
        }
        let before = self.feed.latest();
        let acted_at = Instant::now();
        let (mut output, _) = self.execute(call);
        if !acts || !output.starts_with("ok") {
            return output;
        }
        // What the action did: the picture after it goes ahead of the answer.
        let limits = if opens { (4000, 1200) } else { (2500, 1200) };
        let look = |feed: &crate::capture::LiveFeed, since: Instant| match &before {
            Some(b) if opens || click.is_some() => {
                let (f, changed) = feed.wait_reaction(
                    b,
                    since,
                    live::CHANGE_MIN,
                    Duration::from_millis(limits.0),
                    Duration::from_millis(limits.1),
                );
                f.map(|f| (f, changed))
            }
            _ => feed.wait_settled(since, Duration::from_millis(1500)).map(|f| {
                let changed = before.as_ref().is_none_or(|b| f.difference(b) >= live::CHANGE_MIN);
                (f, changed)
            }),
        };
        let mut seen = look(&self.feed, acted_at);
        // A press through Accessibility that the page ignored: the pointer.
        if matches!(seen, Some((_, false)) if click.is_some() && output.contains(super::PRESSED))
            && let Some(Ok(_)) = self.click_pressed_with_pointer()
        {
            output = output.replace(super::PRESSED, live::PRESSED_THEN_POINTER);
            seen = look(&self.feed, Instant::now());
        }
        let Some((f, changed)) = seen else { return output };
        self.frame_size = (f.width, f.height);
        *talk.shown.lock() = f.captured;
        let _ = tx.send(Input::Frame(f.jpeg.to_vec()));
        if let Some(p) = click {
            habits.stuck.record(p, changed);
            self.note_click(changed);
            habits.reclick.record(&target, p, changed, Instant::now());
            if !changed {
                output.push_str(
                    "; but the screen barely changed. Fine if it was a small change (the cursor in a text box: type \
                     next; a checkbox); otherwise the click probably missed: look at the picture before trying again.",
                );
            }
        } else if opens && !changed {
            output.push_str("; nothing has appeared yet (it may still be loading). Don't open it again; look at the next picture.");
        } else if changed {
            habits.stuck.reset();
        }
        output
    }
}

/// Asks for an answer that got lost.
const GO_ON: &str = "(Your last answer didn't arrive. Look at the screen and go on with what I asked; if it is done, say so.)";

fn answer(tx: &Sender<Input>, call: &ToolCall, output: String) {
    let _ = tx.send(Input::ToolResult { call_id: call.id.clone(), name: call.name.clone(), output });
}

/// The language of the call: its own setting, else the voice one, else English.
fn language(cfg: &Config) -> String {
    let set = |l: &Option<String>| l.clone().filter(|l| !l.trim().is_empty());
    set(&cfg.realtime.language).or_else(|| set(&cfg.voice.language)).unwrap_or_else(|| "en-US".into())
}

/// Tools that only make sense for a model that takes turns: it says itself
/// when it is finished, answers and asks out loud, and needs no telling to wait.
const TURN_TOOLS: &[&str] = &["done", "say", "ask_user"];
/// What `hand` does, a list at a time.
const HAND_MOVES: &[&str] = &["open_app", "open_url", "click", "move_mouse", "type_text", "key", "scroll", "wait"];

/// How to work the computer. How to talk is `voice_brief`'s.
const PROMPT: &str = "\
You work the user's computer for them with tools while you talk with them. You both see its screen.

How to work:
- Start at once, and go on until everything they asked is done. A small remark of theirs doesn't end the work; \
new instructions change it.
- Your hand is the tool `hand`. Give it a list of everything you can already foresee, in order, not just the next move: \
it does them by itself, one right after another, and shows you the screen after the last. Opening an app and \
using it is one list (open_app, type, key enter); so is a whole search form (click a field, type, press enter, click the \
next). Never give a list that only waits or only opens something: the hand waits for what it needs by itself.
- Name what to click by its label, exactly as on screen; the hand finds it and waits for it to appear. It looks in the app in \
front, so begin with open_app unless a result just said that app is in front. Give x and y as \
well when several things have that label, and alone for things without one.
- A result comes with a picture of the screen. Believe it over what you expected, and never say something worked that \
it doesn't show. If a move didn't work, try another way; don't repeat it.
- To write an email use compose_email. In Blender use blender_script with one complete script.
- For anything that sends, posts, submits, pays, shares or deletes for good, set sensitive to true with a short reason. \
If a result says the user's OK is needed, ask them in one short sentence, and after they agree make exactly the same \
call again.
- To show the user where something is, use annotate.

How to talk while you work:
- Don't announce steps or read them back; they see the screen. When everything is done, say so in a few words, once.
- If they say to stop or wait, do that.
- When you really can't go on without knowing something, ask.";

/// What a call starts with: the instructions and the tools.
pub(crate) fn setup(cfg: &Config, screen: (i32, i32)) -> (String, Vec<ToolSpec>) {
    let mut system = format!(
        "{PROMPT}\n\nComputer: {}, main display {}x{} points. Coordinates are 0-1000 on both axes, (0,0) top left. \
         Your own window and control bar are not in the pictures. Today is {}.",
        std::env::consts::OS,
        screen.0,
        screen.1,
        chrono::Local::now().format("%A %Y-%m-%d"),
    );
    // Names are what speech gets wrong most; these are the ones likely meant.
    let apps = crate::apps::names();
    if !apps.is_empty() {
        system.push_str(&format!(
            "\n\nApps on this computer: {}. The user may name one of these; if what you heard fits none and you are not \
             sure, ask which one instead of opening a guess.",
            apps.join(", ")
        ));
    }
    let skills = crate::skills::active(&cfg.skills);
    system.push_str(&super::extensions_prompt(&skills, false));
    let mut specs = crate::tools::specs();
    specs.extend(super::extension_specs(&skills));
    specs.retain(|s| !TURN_TOOLS.contains(&s.name) && !HAND_MOVES.contains(&s.name));
    specs.insert(0, super::hand::spec());
    (system, specs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talk() -> Talk {
        Talk::new(Instant::now())
    }

    #[test]
    fn stop_lasts_until_the_user_asks_for_something() {
        let t = talk();
        assert!(t.refuses(0).is_none());
        assert_eq!(t.words("停！"), Heard::Command(Intent::Stop));
        assert!(t.refuses(0).is_some_and(|w| w.contains("stop")));
        // What the model still sends doesn't start it again; the user does.
        assert!(t.refuses(t.round.load(SeqCst)).is_some());
        assert_eq!(t.words("改成打開備忘錄"), Heard::Request);
        assert!(t.refuses(t.round.load(SeqCst)).is_none());
    }

    #[test]
    fn waiting_keeps_the_line_and_new_words_drop_it() {
        let t = talk();
        let round = t.round.load(SeqCst);
        assert_eq!(t.words("等一下"), Heard::Command(Intent::Pause));
        assert!(t.paused.load(SeqCst) && t.refuses(round).is_none(), "in line, not refused");
        assert_eq!(t.words("好，繼續"), Heard::Command(Intent::Resume));
        assert!(!t.paused.load(SeqCst) && t.refuses(round).is_none());
        t.words("等等");
        assert_eq!(t.words("我想查的是大阪不是東京"), Heard::Request);
        assert!(!t.paused.load(SeqCst));
        assert!(t.refuses(round).is_some_and(|w| w.contains("something else")));
        // Talking along while it works changes nothing in line.
        let round = t.round.load(SeqCst);
        t.words("這個網站好漂亮");
        assert!(t.refuses(round).is_none());
    }

    #[test]
    fn only_the_user_can_agree_and_only_to_what_was_asked() {
        let t = talk();
        assert!(!t.may("send it") && !t.may("send it"), "asking again is not an OK");
        assert_eq!(t.words("可以"), Heard::Command(Intent::Yes));
        assert!(t.may("send it"));
        assert!(!t.may("send it"), "one OK, one action");
        t.words("好");
        assert!(!t.may("delete all"), "an OK for something else");
        t.words("不要");
        assert!(!t.may("delete all"));
        t.answer(true);
        t.stop();
        assert!(!t.may("delete all"), "stop takes the OK back");
        // Nothing was asked: "yes" is talk.
        assert_eq!(talk().words("可以"), Heard::Request);
    }

    #[test]
    fn an_old_ok_is_none() {
        let t = talk();
        t.may("pay");
        t.answer(true);
        t.held.lock().as_mut().unwrap().at -= OK_LASTS + Duration::from_secs(1);
        assert!(!t.may("pay"));
    }

    #[test]
    fn a_model_without_turns_gets_no_tools_for_them() {
        let (system, specs) = setup(&Config::default(), (1470, 956));
        assert!(specs[0].name == super::super::hand::TOOL);
        for name in TURN_TOOLS.iter().chain(HAND_MOVES) {
            assert!(!specs.iter().any(|s| s.name == *name), "{name}");
        }
        assert!(!system.contains("call done") && !system.contains("each turn"));
    }

    #[test]
    fn a_renewed_session_is_told_what_was_going_on() {
        let mut m = Memo::default();
        assert!(m.retell().is_none());
        m.asked("book a flight");
        (0..12).for_each(|n| m.did(format!("step {n}")));
        let t = m.retell().unwrap();
        assert!(t.contains("book a flight") && t.contains("step 11") && !t.contains("step 3;"));
    }

    /// Stands in for the hands, so a probe moves nothing on this Mac.
    pub(super) static ACT: std::sync::OnceLock<fn(&ToolCall, &Talk) -> String> = std::sync::OnceLock::new();

    /// A whole call with the configured model: recordings are spoken to it at
    /// the pace of a microphone, and every action takes 3 seconds and does
    /// nothing. Prints when the user speaks, what is done, and what is heard.
    /// `PROBE_TALK="0:a.wav|9:b.wav"` (seconds, 48 kHz 16-bit mono)
    /// `cargo test --release duplex_probe -- --ignored --nocapture`
    #[test]
    #[ignore = "talks to the live model; needs the realtime key"]
    fn duplex_probe() {
        static T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        let at = || T0.get().map_or(0.0, |t| t.elapsed().as_secs_f32());
        let _ = ACT.set(|call, talk| {
            let at = || T0.get().map_or(0.0, |t| t.elapsed().as_secs_f32());
            println!("{:>6.1} hands: {} {}", at(), call.name, call.args);
            let what = format!("{} {}", call.name, call.args["target"]);
            if call.args["sensitive"] == true && !talk.may(&what) {
                println!("{:>6.1} hands: waits for an OK", at());
                return super::super::ask_first("it sends");
            }
            std::thread::sleep(Duration::from_secs(3));
            println!("{:>6.1} hands: done {}", at(), call.name);
            "ok; it worked, the screen shows it".into()
        });
        let mut cfg = Config::load().expect("config");
        cfg.privacy.save_transcripts = false;
        let shared = Shared::new(cfg.clone());
        let (cmds, rx) = crossbeam_channel::unbounded();
        let feed = crate::capture::LiveFeed::start(shared.clone());
        let mut agent = Agent::new(shared.clone(), feed, Arc::new(crate::usage::Usage::load()), rx);
        let plan = std::env::var("PROBE_TALK").expect("PROBE_TALK");
        let ui = shared.clone();
        std::thread::spawn(move || {
            while !ui.live.load(SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            let t0 = *T0.get_or_init(Instant::now);
            let mut audio: Vec<f32> = Vec::new();
            for part in plan.split('|') {
                let (when, file) = part.split_once(':').unwrap();
                audio.resize((when.parse::<f32>().unwrap() * 48_000.0) as usize, 0.0);
                let raw = std::fs::read(file).unwrap();
                let data = raw.windows(4).position(|w| w == b"data").unwrap() + 8;
                audio.extend(raw[data..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0));
            }
            audio.extend(std::iter::repeat_n(0.0, 48_000 * 14));
            let mic = ui.mic_tap.lock().clone().unwrap();
            let mut told = 0;
            for (n, chunk) in audio.chunks(960).enumerate() {
                std::thread::sleep(Duration::from_millis(20 * n as u64).saturating_sub(t0.elapsed()));
                let _ = mic.send((chunk.to_vec(), 48_000));
                let feed = &ui.ui.lock().feed;
                for f in feed.iter().skip(told) {
                    println!("{:>6.1} {:?}: {}", t0.elapsed().as_secs_f32(), f.kind, f.text);
                }
                told = feed.len();
            }
            let _ = cmds.send(AgentCmd::Live(false));
        });
        let mut rt = cfg.realtime.clone();
        rt.language = Some(language(&cfg));
        let (system, specs) = setup(&cfg, (1470, 956));
        agent.coord_space = CoordinateSpace::Normalized1000;
        let end = agent.converse(&rt, &system, &specs, None);
        println!("{:>6.1} end", at());
        assert!(matches!(end, End::HungUp), "the call dropped");
    }
}

//! The Settings page of the chat window: everything in `config.toml`, edited
//! as a draft and applied with Save. API keys are never shown; a new key can
//! be pasted and is written to a private key file (`0600`) that the config
//! points to with `api_key_file`.

use crate::i18n::{tr, trf};
use super::theme::{body, Palette};
use super::{host_of, open_path, pill, section, segmented, shortcut_hint, SETTINGS_SHORTCUT};
use crate::config::{
    parse_hex_color, to_hex_color, CoordinateSpace, Config, McpServerConfig, ModelConfig, MouseSpeed, Provider,
    PhoneAccess, RealtimeProvider, SpeechEngine, SpeedTier, TerminalGuard, ToolProtocol,
};
use crate::mcp::{self, ServerStatus};
use crate::shared::Shared;
use crate::skills;
use egui::{vec2, Align, Color32, CornerRadius, Frame, Layout, Margin, RichText, Stroke, Ui};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const COLUMN: f32 = 680.0;
const LABEL_W: f32 = 150.0;

#[derive(Default)]
enum Test {
    #[default]
    Idle,
    Running,
    Ok(usize),
    Failed(String),
}

pub struct SettingsPage {
    draft: Config,
    /// The config the draft started from (to tell edits from outside changes).
    baseline: String,
    status: Option<(String, bool)>,
    /// "Paste a new key" fields: main, fastest, eyes.
    new_key: [String; 3],
    tests: [Arc<parking_lot::Mutex<Test>>; 3],
    /// Installed skills, re-read every couple of seconds.
    skills: Vec<skills::Skill>,
    skills_read: Option<Instant>,
    new_skill: Option<NewSkill>,
    skill_import: String,
    confirm_delete: Option<PathBuf>,
    mcp_form: McpForm,
    /// "Paste a new key" for the realtime provider.
    rt_key: String,
    /// Signing in to a live server, while it runs off the UI thread.
    sign_in: Arc<parking_lot::Mutex<SignIn>>,
    /// "Paste a new key" for the decider, and its connection check.
    jev_key: String,
    jev_test: Arc<parking_lot::Mutex<Option<Result<String, String>>>>,
    /// Lid-closed mode: whether system sleep is off (read from pmset), and
    /// the result of the last switch (runs off the UI thread: macOS asks
    /// for a password).
    lid: Arc<parking_lot::Mutex<LidState>>,
}

#[derive(Default)]
enum SignIn {
    #[default]
    Idle,
    /// The code to confirm in the browser, once there is one.
    Waiting(Option<(String, String)>),
    /// Where the token was written, or what went wrong.
    Ended(Result<String, String>),
}

fn sign_in(endpoint: String, app: String, state: Arc<parking_lot::Mutex<SignIn>>, ctx: egui::Context) {
    *state.lock() = SignIn::Waiting(None);
    std::thread::spawn(move || {
        let run = || -> anyhow::Result<String> {
            let login = crate::account::begin(&endpoint, &app, "Mac")?;
            *state.lock() = SignIn::Waiting(Some((login.user_code.clone(), login.verification_url.clone())));
            ctx.open_url(egui::OpenUrl::new_tab(&login.verification_url));
            ctx.request_repaint();
            write_key_file(&endpoint, &crate::account::finish(&endpoint, &login)?)
        };
        let result = run().map_err(|e| format!("{e:#}"));
        *state.lock() = SignIn::Ended(result);
        ctx.request_repaint();
    });
}

#[derive(Default)]
struct LidState {
    on: Option<bool>,
    busy: bool,
    error: Option<String>,
}

#[derive(Default)]
struct NewSkill {
    name: String,
    description: String,
    instructions: String,
}

#[derive(Clone, Copy, PartialEq, Default)]
enum McpKind {
    #[default]
    Command,
    Url,
}

#[derive(Default)]
struct McpForm {
    custom_open: bool,
    kind: McpKind,
    name: String,
    command_line: String,
    env: String,
    url: String,
    headers: String,
    json_open: bool,
    json: String,
}

fn snapshot(c: &Config) -> String {
    format!("{c:?}")
}

impl SettingsPage {
    pub fn new(shared: &Shared) -> Self {
        let draft = shared.config.read().clone();
        Self {
            baseline: snapshot(&draft),
            draft,
            status: None,
            new_key: Default::default(),
            tests: Default::default(),
            skills: Vec::new(),
            skills_read: None,
            new_skill: None,
            skill_import: String::new(),
            confirm_delete: None,
            mcp_form: McpForm::default(),
            rt_key: String::new(),
            sign_in: Default::default(),
            jev_key: String::new(),
            jev_test: Default::default(),
            lid: Arc::new(parking_lot::Mutex::new(LidState { on: Some(crate::awake::lid_mode()), ..Default::default() })),
        }
    }

    fn dirty(&self) -> bool {
        snapshot(&self.draft) != self.baseline
    }

    /// Draw the page. Returns true when the user closes it.
    pub fn ui(&mut self, ui: &mut Ui, pal: &Palette, shared: &Shared) -> bool {
        // Changes made elsewhere (model picker, bar settings) flow in while
        // there are no unsaved edits here.
        let live = shared.config.read().clone();
        let live_s = snapshot(&live);
        if live_s != self.baseline && !self.dirty() {
            self.draft = live;
            self.baseline = live_s;
        }

        let mut close = false;
        let avail = ui.available_rect_before_wrap();
        let footer_h = 64.0;
        let body_rect = egui::Rect::from_min_max(avail.min, egui::pos2(avail.max.x, avail.max.y - footer_h));
        let mut bui = ui.new_child(egui::UiBuilder::new().max_rect(body_rect));
        egui::ScrollArea::vertical()
            .id_salt("osk-settings-scroll")
            .auto_shrink([false, false])
            .show(&mut bui, |ui| {
                column(ui, |ui| {
                    ui.add_space(18.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr("Settings")).size(24.0).color(pal.text).variation("wght", 600.0));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if pill(ui, pal, tr("Done"), false)
                                .on_hover_text(shortcut_hint(ui.ctx(), tr("Close settings"), &SETTINGS_SHORTCUT))
                                .clicked()
                            {
                                close = true;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    self.model_section(ui, pal);
                    self.voice_section(ui, pal);
                    self.live_section(ui, pal);
                    self.decider_section(ui, pal);
                    self.behavior_section(ui, pal);
                    self.phone_section(ui, pal);
                    self.overlay_section(ui, pal);
                    self.skills_section(ui, pal);
                    self.mcp_section(ui, pal, shared);
                    self.usage_section(ui, pal, shared);
                    ui.add_space(24.0);
                });
            });

        // Footer with Save / Revert, always visible.
        let frect = egui::Rect::from_min_max(egui::pos2(avail.min.x, avail.max.y - footer_h), avail.max);
        ui.painter().hline(frect.x_range(), frect.top(), Stroke::new(1.0, pal.surface_stroke.gamma_multiply(0.6)));
        let mut fui = ui.new_child(egui::UiBuilder::new().max_rect(frect.shrink2(vec2(0.0, 14.0))));
        column(&mut fui, |ui| {
            ui.horizontal(|ui| {
                let dirty = self.dirty();
                let save = ui.add_enabled(
                    dirty,
                    egui::Button::new(RichText::new(tr("Save")).size(13.5).color(if dirty { pal.on_primary } else { pal.muted }))
                        .fill(if dirty { pal.primary } else { pal.raised })
                        .corner_radius(CornerRadius::same(16))
                        .min_size(vec2(72.0, 30.0)),
                );
                if save.clicked() {
                    self.save(shared);
                }
                if ui
                    .add_enabled(
                        dirty,
                        egui::Button::new(RichText::new(tr("Revert")).size(13.5).color(pal.text))
                            .fill(pal.raised)
                            .stroke(Stroke::new(1.0, pal.surface_stroke))
                            .corner_radius(CornerRadius::same(16))
                            .min_size(vec2(72.0, 30.0)),
                    )
                    .clicked()
                {
                    self.draft = shared.config.read().clone();
                    self.baseline = snapshot(&self.draft);
                    self.status = Some((tr("Changes discarded.").into(), true));
                }
                match &self.status {
                    Some((msg, ok)) => {
                        ui.label(RichText::new(msg).size(12.5).color(if *ok { pal.muted } else { pal.danger }));
                    }
                    None if dirty => {
                        ui.label(RichText::new(tr("Unsaved changes")).size(12.5).color(pal.warn));
                    }
                    None => {}
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if pill(ui, pal, tr("Transcripts"), false).clicked() {
                        open_path(&Config::data_dir().join("transcripts"));
                    }
                    if pill(ui, pal, tr("Open config file"), false)
                        .on_hover_text(Config::path().display().to_string())
                        .clicked()
                    {
                        open_path(&Config::path());
                    }
                });
            });
        });
        if self.dirty() && self.status.as_ref().is_some_and(|(m, _)| m == tr("Saved.")) {
            self.status = None;
        }
        close
    }

    fn save(&mut self, shared: &Shared) {
        if let Err(e) = validate(&self.draft) {
            self.status = Some((e, false));
            return;
        }
        match self.draft.save() {
            Ok(()) => {
                *shared.config.write() = self.draft.clone();
                mcp::Hub::global().sync(&self.draft.mcp.servers);
                self.baseline = snapshot(&self.draft);
                self.status = Some((tr("Saved.").into(), true));
                shared.repaint();
            }
            Err(e) => self.status = Some((trf("Couldn't save: {}", &[&format!("{:#}", e)]), false)),
        }
    }

    // ------------------------------------------------------------------
    // Sections
    // ------------------------------------------------------------------

    fn model_section(&mut self, ui: &mut Ui, pal: &Palette) {
        section(ui, pal, tr("Model"));
        card(ui, pal, |ui| {
            let (keys, tests) = (&mut self.new_key, &self.tests);
            let status = &mut self.status;
            model_fields(ui, pal, &mut self.draft.model, "main", &mut keys[0], &tests[0], status);
        });

        section(ui, pal, tr("Fastest model"));
        card(ui, pal, |ui| {
            let mut on = self.draft.fastest_model.is_some();
            if ui
                .checkbox(&mut on, tr("Use a separate, faster model when Speed is set to Fastest"))
                .changed()
            {
                self.draft.fastest_model = on.then(|| self.draft.model.clone());
            }
            if let Some(m) = self.draft.fastest_model.as_mut() {
                ui.add_space(4.0);
                model_fields(ui, pal, m, "fastest", &mut self.new_key[1], &self.tests[1], &mut self.status);
            }
        });

        section(ui, pal, tr("Eyes"));
        card(ui, pal, |ui| {
            let mut on = self.draft.eyes.is_some();
            if ui
                .checkbox(&mut on, tr("Use a vision model to describe the screen (for text-only models like Hermes)"))
                .changed()
            {
                self.draft.eyes = on.then(|| ModelConfig { vision: true, ..self.draft.model.clone() });
            }
            if self.draft.eyes.is_none() && !self.draft.model.vision {
                ui.label(
                    RichText::new(tr("The main model can't see images, so it needs an eyes model to use the computer."))
                        .size(12.5)
                        .color(pal.warn),
                );
            }
            if let Some(m) = self.draft.eyes.as_mut() {
                ui.add_space(4.0);
                model_fields(ui, pal, m, "eyes", &mut self.new_key[2], &self.tests[2], &mut self.status);
            }
        });
    }

    fn voice_section(&mut self, ui: &mut Ui, pal: &Palette) {
        section(ui, pal, tr("Voice"));
        let v = &mut self.draft.voice;
        card(ui, pal, |ui| {
            row(ui, pal, tr("Voice input"), |ui| {
                ui.checkbox(&mut v.enabled, tr("Enabled"));
            });
            row(ui, pal, tr("Speech to text"), |ui| {
                segmented(
                    ui,
                    pal,
                    &mut v.engine,
                    &[
                        (SpeechEngine::System, tr("On this Mac"), tr("The system recognizer, on the device. No key.")),
                        (SpeechEngine::Api, tr("Server"), tr("An OpenAI-compatible /audio/transcriptions server")),
                    ],
                );
            });
            row(ui, pal, tr("Language"), |ui| {
                opt_text(ui, &mut v.language, tr("System language (e.g. en-US)"), 220.0);
            });
            if v.engine == SpeechEngine::Api {
                row(ui, pal, tr("Server URL"), |ui| {
                    text(ui, &mut v.base_url, "https://api.openai.com/v1", f32::INFINITY);
                });
                row(ui, pal, tr("Model"), |ui| {
                    text(ui, &mut v.model, crate::config::OPENAI_TRANSCRIBE_MODEL, 260.0);
                });
                row(ui, pal, tr("Key variable"), |ui| {
                    text(ui, &mut v.api_key_env, "OPENAI_API_KEY", 260.0);
                });
                row(ui, pal, tr("Key file"), |ui| {
                    opt_text(ui, &mut v.api_key_file, "~/.config/varvis/voice.key", f32::INFINITY);
                });
                row(ui, pal, tr("Key"), |ui| {
                    ui.label(RichText::new(key_source(v.api_key.as_deref(), &v.api_key_env, v.api_key_file.as_deref())).size(12.5).color(pal.muted));
                });
            }
            row(ui, pal, "", |ui| {
                ui.checkbox(&mut v.early_start, tr("Start while I'm still talking"));
            });
            row(ui, pal, tr("Pause ends phrase"), |ui| {
                ui.add(egui::Slider::new(&mut v.pause_seconds, 0.2..=2.0).suffix(" s"));
            });
            row(ui, pal, tr("Silence level"), |ui| {
                ui.add(egui::Slider::new(&mut v.silence_threshold, 0.001..=0.08).logarithmic(true))
                    .on_hover_text(tr("Microphone level below which audio counts as silence. Raise it in a noisy room."));
            });
            row(ui, pal, "", |ui| {
                ui.checkbox(&mut v.speak_replies, tr("Read replies aloud"));
            });
            if v.speak_replies {
                row(ui, pal, tr("Text to speech"), |ui| {
                    segmented(
                        ui,
                        pal,
                        &mut v.tts_engine,
                        &[
                            (SpeechEngine::System, tr("On this Mac"), tr("System voices, on the device. No key.")),
                            (SpeechEngine::Api, tr("Server"), tr("An OpenAI-compatible /audio/speech server (Kokoro-FastAPI, LocalAI)")),
                        ],
                    );
                });
                let api = v.tts_engine == SpeechEngine::Api;
                row(ui, pal, tr("Reply voice"), |ui| {
                    let hint = if api { "af_heart, alloy…" } else { tr("Best installed (e.g. Zoe (Premium))") };
                    opt_text(ui, &mut v.tts_voice, hint, 260.0);
                    if ui.button(tr("Test")).clicked() {
                        crate::speech::speak(
                            tr("Hi! This is how I'll sound when I talk to you."),
                            &crate::speech::Settings::from(v),
                        );
                    }
                });
                if api {
                    row(ui, pal, tr("Server URL"), |ui| {
                        let hint = if crate::config::is_openai(&v.base_url) {
                            "http://localhost:8880/v1"
                        } else {
                            tr("Same as speech to text")
                        };
                        opt_text(ui, &mut v.tts_base_url, hint, f32::INFINITY);
                    });
                    if v.tts_url().is_some_and(|u| crate::config::is_openai(&u)) {
                        row(ui, pal, "", |ui| {
                            ui.label(
                                RichText::new(
                                    tr("OpenAI shuts down its speech models on January 6, 2027. Use another server, \
                                     or the voices on this computer."),
                                )
                                .size(12.0)
                                .color(pal.muted),
                            );
                        });
                    }
                    row(ui, pal, tr("Model"), |ui| {
                        text(ui, &mut v.tts_model, crate::config::DEFAULT_TTS_MODEL, 260.0);
                    });
                    row(ui, pal, tr("Key file"), |ui| {
                        opt_text(ui, &mut v.tts_api_key_file, tr("Same key as speech to text"), f32::INFINITY);
                    });
                } else {
                    row(ui, pal, "", |ui| {
                        ui.label(
                            RichText::new(
                                tr("For a natural voice, add a Premium voice (System Settings → Accessibility → \
                                 Spoken Content → System voice → Manage Voices), or pick a Siri voice there."),
                            )
                            .size(12.0)
                            .color(pal.muted),
                        );
                    });
                }
            }
        });
    }

    fn decider_section(&mut self, ui: &mut Ui, pal: &Palette) {
        section(ui, pal, tr("Decision model (Jev)"));
        let status = &mut self.status;
        let new_key = &mut self.jev_key;
        let test = self.jev_test.clone();
        let d = &mut self.draft.decider;
        card(ui, pal, |ui| {
            let mut on = d.is_some();
            row(ui, pal, "", |ui| {
                ui.checkbox(&mut on, tr("Settle unsure clicks and check \"done\" with TypeSafe's Jev"));
            });
            if on != d.is_some() {
                *d = on.then(crate::config::DeciderConfig::default);
            }
            row(ui, pal, "", |ui| {
                ui.label(
                    RichText::new(
                        tr("Asked only when a click's target is unclear or a task's end isn't confirmed; \
                         about 0.1 s each. Its answer counts only when it is sure. Screenshots are sent \
                         only for clicks on things nothing on screen names."),
                    )
                    .size(12.0)
                    .color(pal.muted),
                );
            });
            let Some(c) = d.as_mut() else { return };
            row(ui, pal, tr("Endpoint"), |ui| {
                text(ui, &mut c.base_url, "https://api.typesafe.ai", 260.0);
            });
            row(ui, pal, tr("Model"), |ui| {
                text(ui, &mut c.model, "jev-latest", 260.0);
            });
            row(ui, pal, tr("Use at confidence"), |ui| {
                ui.add(egui::Slider::new(&mut c.min_confidence, 0.5..=0.95));
            });
            row(ui, pal, tr("API key"), |ui| {
                let src = key_source(c.api_key.as_deref(), &c.api_key_env, c.api_key_file.as_deref());
                ui.label(RichText::new(src).size(12.5).color(pal.muted));
            });
            row(ui, pal, tr("New key"), |ui| {
                ui.add(egui::TextEdit::singleline(new_key).password(true).hint_text(tr("Paste a key")).desired_width(260.0));
                if ui.add_enabled(!new_key.trim().is_empty(), egui::Button::new(tr("Save key"))).clicked() {
                    match write_key_file(&c.base_url, new_key.trim()) {
                        Ok(display) => {
                            c.api_key_file = Some(display.clone());
                            *status = Some((trf("Key written to {}. Press Save to use it.", &[&display]), true));
                        }
                        Err(e) => *status = Some((trf("Couldn't write the key: {}", &[&format!("{:#}", e)]), false)),
                    }
                    new_key.clear();
                }
            });
            row(ui, pal, "", |ui| {
                if ui.button(tr("Check connection")).clicked() {
                    *test.lock() = Some(Ok(tr("checking…").into()));
                    let cfg = c.clone();
                    let test = test.clone();
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || {
                        let r = crate::decider::ping(&cfg).map(|t| trf("Jev answered in {} ms", &[&(t.as_millis())]));
                        *test.lock() = Some(r);
                        ctx.request_repaint();
                    });
                }
                match &*test.lock() {
                    Some(Ok(m)) => {
                        ui.label(RichText::new(m).size(12.5).color(pal.muted));
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(trf("Failed: {}", &[&e])).size(12.5).color(pal.danger));
                    }
                    None => {}
                }
            });
        });
    }

    fn live_section(&mut self, ui: &mut Ui, pal: &Palette) {
        section(ui, pal, tr("Live (realtime voice + video)"));
        let r = &mut self.draft.realtime;
        let status = &mut self.status;
        let new_key = &mut self.rt_key;
        let signing = &self.sign_in;
        card(ui, pal, |ui| {
            row(ui, pal, "", |ui| {
                ui.checkbox(&mut r.enabled, tr("Talk live: the mic streams my voice and the screen straight to the model"));
            });
            row(ui, pal, "", |ui| {
                ui.label(
                    RichText::new(
                        tr("The model hears you and watches the screen continuously, answers in its own voice and \
                         stops when you talk over it. Needs a realtime model: Gemini Live, OpenAI Realtime or a GPT Live server. \
                         Audio and video are streamed, never stored."),
                    )
                    .size(12.0)
                    .color(pal.muted),
                );
            });
            row(ui, pal, tr("Type"), |ui| {
                let was = r.provider.full_duplex();
                let mut duplex = was;
                segmented(
                    ui,
                    pal,
                    &mut duplex,
                    &[
                        (true, tr("Full duplex"), tr("Listens all the time, also while it talks and works. The microphone stays on until you turn it off")),
                        (false, tr("Turn by turn"), tr("You say something, it answers and acts, then it's your turn again")),
                    ],
                );
                if duplex != was {
                    r.provider = if duplex { RealtimeProvider::WealthyV } else { RealtimeProvider::Gemini };
                }
            });
            row(ui, pal, tr("Provider"), |ui| {
                let all = [
                        (RealtimeProvider::WealthyV, "WealthyV", tr("Talks and listens at the same time; sign in with your account")),
                        (RealtimeProvider::Gemini, "Gemini Live", tr("Google AI Studio key (GEMINI_API_KEY)")),
                        (RealtimeProvider::OpenAi, "OpenAI Realtime", tr("OpenAI key (OPENAI_API_KEY)")),
                        (RealtimeProvider::Live, "GPT Live", tr("Any server that speaks the GPT Live protocol")),
                ];
                let duplex = r.provider.full_duplex();
                let of_type: Vec<_> = all.into_iter().filter(|(p, _, _)| p.full_duplex() == duplex).collect();
                segmented(ui, pal, &mut r.provider, &of_type);
            });
            let (default_model, default_voice, host) = match r.provider {
                RealtimeProvider::Gemini => (
                    crate::realtime::gemini::DEFAULT_MODEL,
                    "Kore, Puck, Aoede…",
                    "https://generativelanguage.googleapis.com",
                ),
                RealtimeProvider::OpenAi => (
                    crate::realtime::openai::DEFAULT_MODEL,
                    crate::realtime::openai::DEFAULT_VOICE,
                    "https://api.openai.com",
                ),
                RealtimeProvider::Live | RealtimeProvider::WealthyV => (tr("the server's own"), tr("the server's own"), ""),
            };
            if r.provider.full_duplex() {
                row(ui, pal, tr("Server"), |ui| {
                    opt_text(ui, &mut r.endpoint, "wss://example.com/v1/live/sessions", 260.0);
                });
                row(ui, pal, tr("Tool model"), |ui| {
                    opt_text(ui, &mut r.delegate, tr("same as the model"), 260.0);
                });
                row(ui, pal, tr("Account"), |ui| {
                    let mut now = signing.lock();
                    match &*now {
                        SignIn::Waiting(None) => {
                            ui.spinner();
                        }
                        SignIn::Waiting(Some((code, url))) => {
                            ui.label(RichText::new(trf("Confirm this code in the browser: {}", &[&code])).size(12.5));
                            ui.hyperlink_to(tr("Open again"), url);
                        }
                        SignIn::Ended(Err(e)) => {
                            ui.label(RichText::new(e).size(12.5).color(pal.danger));
                        }
                        _ => {}
                    }
                    let waiting = matches!(&*now, SignIn::Waiting(_));
                    if let SignIn::Ended(Ok(display)) = &*now {
                        r.api_key_file = Some(display.clone());
                        *status = Some((tr("Signed in. Press Save to use it.").into(), true));
                        *now = SignIn::Idle;
                    }
                    drop(now);
                    let there = r.endpoint.as_deref().is_some_and(|e| !e.trim().is_empty());
                    if ui.add_enabled(there && !waiting, egui::Button::new(tr("Sign in"))).on_hover_text(tr("Instead of a key, on servers that offer it")).clicked() {
                        sign_in(r.endpoint.clone().unwrap_or_default(), r.app.clone(), signing.clone(), ui.ctx().clone());
                    }
                });
            }
            let host = if host.is_empty() { r.endpoint.clone().unwrap_or_default() } else { host.to_string() };
            row(ui, pal, tr("Model"), |ui| {
                opt_text(ui, &mut r.model, default_model, 260.0);
            });
            row(ui, pal, tr("Voice"), |ui| {
                opt_text(ui, &mut r.voice, default_voice, 260.0);
            });
            row(ui, pal, tr("Frames / second"), |ui| {
                ui.add(egui::Slider::new(&mut r.frames_per_second, 0.2..=2.0));
            });
            let env = r.api_key_env.clone().unwrap_or_else(|| r.provider.key_env().into());
            row(ui, pal, tr("API key"), |ui| {
                let src = key_source(None, &env, r.api_key_file.as_deref());
                ui.label(RichText::new(src).size(12.5).color(pal.muted));
            });
            row(ui, pal, tr("New key"), |ui| {
                ui.add(
                    egui::TextEdit::singleline(new_key)
                        .password(true)
                        .hint_text(tr("Paste a key"))
                        .desired_width(260.0),
                );
                if ui.add_enabled(!new_key.trim().is_empty(), egui::Button::new(tr("Save key"))).clicked() {
                    match write_key_file(&host, new_key.trim()) {
                        Ok(display) => {
                            r.api_key_file = Some(display.clone());
                            *status = Some((trf("Key written to {}. Press Save to use it.", &[&display]), true));
                        }
                        Err(e) => *status = Some((trf("Couldn't write the key: {}", &[&format!("{:#}", e)]), false)),
                    }
                    new_key.clear();
                }
            });
        });
    }

    fn behavior_section(&mut self, ui: &mut Ui, pal: &Palette) {
        section(ui, pal, tr("Behavior"));
        let b = &mut self.draft.behavior;
        card(ui, pal, |ui| {
            row(ui, pal, tr("Speed"), |ui| {
                segmented(
                    ui,
                    pal,
                    &mut b.speed,
                    &[
                        (SpeedTier::Default, tr("Default"), tr("Full-detail frames and the main model")),
                        (SpeedTier::Fastest, tr("Fastest"), tr("Smaller frames, one frame per turn, and the fastest model if set")),
                    ],
                );
            });
            row(ui, pal, tr("Mouse speed"), |ui| {
                let opts: Vec<(MouseSpeed, &str, &str)> = MouseSpeed::ALL.iter().map(|s| (*s, s.label(), "")).collect();
                segmented(ui, pal, &mut b.mouse_speed, &opts);
            });
            row(ui, pal, tr("Review pause"), |ui| {
                ui.add(egui::Slider::new(&mut b.review_seconds, 0.0..=10.0).suffix(" s"))
                    .on_hover_text(tr("Countdown before other reviewed steps (admin commands, password fields). 0 turns it off."));
            });
            row(ui, pal, "", |ui| {
                ui.checkbox(&mut b.confirm_sends, tr("Wait for my OK before it sends, posts, pays or deletes")).on_hover_text(
                    tr("Clicking Send, Post, Reply after typing, Buy or Delete, and pressing Return in a message box, \
                     wait until you approve (Approve, say \"go ahead\", or the phone). Off: a countdown instead."),
                );
            });
            row(ui, pal, tr("Terminal commands"), |ui| {
                segmented(
                    ui,
                    pal,
                    &mut b.terminal_guard,
                    &[
                        (TerminalGuard::Off, tr("Off"), tr("Run commands without showing them first")),
                        (TerminalGuard::Review, tr("Countdown"), tr("Show each command with the review countdown")),
                        (TerminalGuard::Confirm, tr("Wait for OK"), tr("Show each command and wait for your OK")),
                    ],
                );
            });
            row(ui, pal, tr("Max steps per task"), |ui| {
                ui.add(egui::DragValue::new(&mut b.max_turns).range(1..=2000));
            });
            row(ui, pal, tr("Shortcut"), |ui| {
                text(ui, &mut b.hotkey, "cmd+shift+space", 200.0);
                ui.label(RichText::new(tr("opens the bar or stops · applies after restart")).size(12.0).color(pal.faint));
            });
            row(ui, pal, "", |ui| {
                ui.checkbox(&mut b.open_chat_on_launch, tr("Open the chat window when the app starts"));
            });
            row(ui, pal, "", |ui| {
                ui.checkbox(&mut b.compact, tr("Show as a small orb (click it to type)"));
            });
            row(ui, pal, "", |ui| {
                ui.checkbox(&mut b.stay_awake, tr("Keep the Mac awake while it works"))
                    .on_hover_text(tr("Holds off sleep during a task or live call, and for a minute after."));
            });
            row(ui, pal, "", |ui| {
                ui.checkbox(&mut b.allow_other_apps, tr("Let other apps use Varvis (MCP)")).on_hover_text(
                    tr("Agents such as Claude Code can give it tasks and see the screen through \
                     `varvis --mcp`. Only apps running as you on this Mac can connect."),
                );
            });
            row(ui, pal, "", |ui| {
                ui.checkbox(&mut b.guide_mode, tr("Guide mode: show each step, don't do it")).on_hover_text(
                    tr("Circles where to click and says what to do; you do it. Nothing is clicked, typed or opened."),
                );
            });
            row(ui, pal, "", |ui| {
                ui.checkbox(&mut b.background_clicks, tr("Click without moving the mouse")).on_hover_text(
                    tr("Presses a confirmed button or link through Accessibility, so your pointer stays put. \
                     Anything else is still clicked with the pointer."),
                );
            });
            row(ui, pal, "", |ui| {
                ui.checkbox(&mut b.read_pages, tr("Find buttons on web pages by reading the page")).on_hover_text(
                    tr("Asks Chrome, Brave, Edge, Vivaldi or Safari where a button is: faster and exact. \
                     It only reads the visible tab. Also turn on \"Allow JavaScript from Apple Events\" \
                     in the browser (Chrome: View > Developer; Safari: Develop menu)."),
                );
            });
            let lid = self.lid.clone();
            let mut st = lid.lock();
            row(ui, pal, tr("Lid closed"), |ui| {
                let mut on = st.on.unwrap_or(false);
                let resp = ui.add_enabled(!st.busy, egui::Checkbox::new(&mut on, tr("Keep working with the lid closed")));
                if resp.changed() {
                    st.busy = true;
                    st.error = None;
                    let lid = lid.clone();
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || {
                        let res = crate::awake::set_lid_mode(on);
                        let mut st = lid.lock();
                        st.busy = false;
                        st.on = Some(crate::awake::lid_mode());
                        st.error = res.err().map(|e| format!("{e:#}"));
                        ctx.request_repaint();
                    });
                }
            });
            row(ui, pal, "", |ui| {
                let note = if st.busy {
                    tr("Waiting for your password in the macOS dialog…").to_string()
                } else if let Some(e) = &st.error {
                    trf("Not changed: {}", &[&e])
                } else if st.on == Some(true) {
                    tr("On: the Mac won't sleep at all, even closed in a bag, until you turn this off. \
                     Keep it on power. If your Mac locks when the display turns off, the agent can't \
                     get past the lock screen.")
                        .to_string()
                } else {
                    tr("Off: closing the lid puts the Mac to sleep. Turning it on asks for your admin password \
                     (it runs pmset -a disablesleep 1).")
                        .to_string()
                };
                ui.label(RichText::new(note).size(12.0).color(pal.faint));
            });
        });
    }

    fn phone_section(&mut self, ui: &mut Ui, pal: &Palette) {
        use crate::telegram::Pairing;
        section(ui, pal, tr("Phone"));
        let p = &mut self.draft.phone;
        let tailnet = crate::phone::tailnet();
        card(ui, pal, |ui| {
            row(ui, pal, "", |ui| {
                let resp = ui.checkbox(&mut p.enabled, tr("Show this Mac's screen on my phone, with a live call")).on_hover_text(
                    tr("A page for your phone: the screen live, a call with the agent through the phone's \
                     microphone and speaker, a chat box, and taps that click on the Mac."),
                );
                if resp.changed() && p.enabled && p.token.is_none() {
                    p.token = Some(crate::phone::new_token());
                }
            });
            if p.enabled {
                let token = p.token.clone().unwrap_or_default();
                let key_link = match &tailnet {
                    Some(name) => format!("https://{name}/?k={token}"),
                    None => format!("http://127.0.0.1:{}/?k={token}", p.port),
                };
                // Through Tailscale, a phone on this Mac's account needs no key.
                let sign_in = tailnet.is_some() && !p.access.link_has_key();
                let link = match &tailnet {
                    Some(name) if sign_in => format!("https://{name}/"),
                    _ => key_link.clone(),
                };
                row(ui, pal, tr("Who can open it"), |ui| {
                    segmented(
                        ui,
                        pal,
                        &mut p.access,
                        &[
                            (
                                PhoneAccess::SignIn,
                                tr("Tailscale sign-in"),
                                tr("A phone signed in to Tailscale with this Mac's account opens the plain link. \
                                 Anyone else needs the key link."),
                            ),
                            (
                                PhoneAccess::SignInAndKey,
                                tr("Sign-in and key"),
                                tr("The key link, always; and through Tailscale it must be this Mac's account too."),
                            ),
                            (PhoneAccess::Key, tr("Key only"), tr("Only the key link opens the page.")),
                        ],
                    );
                });
                row(ui, pal, tr("Phone link"), |ui| {
                    ui.label(RichText::new(&link).monospace().size(12.0).color(pal.text));
                    if pill(ui, pal, tr("Copy"), false).clicked() {
                        ui.ctx().copy_text(link.clone());
                    }
                });
                row(ui, pal, tr("Scan"), |ui| {
                    qr(ui, &link, 200.0);
                    let note = if sign_in {
                        tr("Point your phone's camera here. It opens on a phone signed in to Tailscale \
                         with this Mac's account; there's no key in it.")
                    } else {
                        tr("Point your phone's camera here to open the page.")
                    };
                    ui.label(RichText::new(note).size(12.0).color(pal.faint));
                });
                row(ui, pal, "", |ui| {
                    let how = match &tailnet {
                        Some(_) if sign_in => trf("Once, in Terminal: tailscale serve --bg {}  ·  then open the link on your phone \
                             (Tailscale on, same account). Not signed in? The page asks you to sign in.", &[&p.port]),
                        Some(_) => trf("Once, in Terminal: tailscale serve --bg {}  ·  then open the link on your phone (Tailscale on). \
                             Keep it secret: the key opens your screen.", &[&p.port]),
                        None => tr("Install Tailscale on this Mac and your phone (same account), reopen Settings, \
                                 and the link becomes one your phone can open from anywhere.")
                            .to_string(),
                    };
                    ui.label(RichText::new(how).size(12.0).color(pal.faint));
                });
                row(ui, pal, "", |ui| {
                    ui.checkbox(&mut p.direct_control, tr("Let the phone click and type on the Mac directly")).on_hover_text(tr(
                        "Off: the phone shows the screen, and only Varvis acts on the Mac. On: the page gets a hand button \
                         that turns your taps and typing into clicks and keys.",
                    ));
                });
                row(ui, pal, "", |ui| {
                    ui.checkbox(&mut p.on_network, tr("Also on this Wi-Fi without Tailscale (screen only, unencrypted)"));
                    if sign_in
                        && pill(ui, pal, tr("Copy key link"), false)
                            .on_hover_text(tr("For a device not signed in to this Mac's Tailscale account. Keep it secret."))
                            .clicked()
                    {
                        ui.ctx().copy_text(key_link.clone());
                    }
                    if pill(ui, pal, tr("New key"), false).on_hover_text(tr("Links with the old key stop working")).clicked() {
                        p.token = Some(crate::phone::new_token());
                    }
                });
                row(ui, pal, tr("Status"), |ui| {
                    ui.label(RichText::new(crate::phone::status()).size(13.0).color(pal.muted));
                });
            }
        });
        section(ui, pal, tr("Phone: Telegram"));
        let t = &mut self.draft.telegram;
        card(ui, pal, |ui| {
            row(ui, pal, "", |ui| {
                ui.checkbox(&mut t.enabled, tr("Take tasks from my phone through Telegram")).on_hover_text(
                    tr("Text or voice-note a task to your bot from anywhere; it answers with its steps, \
                     screenshots, and Approve / Cancel for sensitive actions."),
                );
            });
            row(ui, pal, tr("Bot token"), |ui| {
                let mut token = t.bot_token.clone().unwrap_or_default();
                ui.add(
                    egui::TextEdit::singleline(&mut token)
                        .password(true)
                        .hint_text(tr("123456:ABC… from @BotFather"))
                        .font(body(13.5))
                        .desired_width(260.0)
                        .margin(Margin::symmetric(8, 5)),
                );
                t.bot_token = (!token.trim().is_empty()).then(|| token.trim().to_string());
            });
            row(ui, pal, "", |ui| {
                ui.label(
                    RichText::new(
                        tr("In Telegram, message @BotFather, send /newbot and paste the token here, then Save."),
                    )
                    .size(12.0)
                    .color(pal.faint),
                );
            });
            row(ui, pal, tr("Status"), |ui| match crate::telegram::pairing() {
                Pairing::Off => {
                    ui.label(RichText::new(tr("Off")).size(13.0).color(pal.muted));
                }
                Pairing::Connecting => {
                    ui.label(RichText::new(tr("Connecting…")).size(13.0).color(pal.muted));
                }
                Pairing::Waiting { bot, code } => {
                    ui.label(RichText::new(trf("Open {} in Telegram and send", &[&bot])).size(13.0).color(pal.text));
                    ui.label(RichText::new(code).monospace().size(15.0).strong().color(pal.text));
                }
                Pairing::Paired { bot, who } => {
                    ui.label(RichText::new(trf("{} takes tasks from {}", &[&bot, &who])).size(13.0).color(pal.text));
                    if pill(ui, pal, tr("Unpair"), false).clicked() {
                        crate::telegram::unpair();
                    }
                }
                Pairing::Error(e) => {
                    ui.label(RichText::new(e).size(12.5).color(pal.danger));
                }
            });
            row(ui, pal, "", |ui| {
                ui.label(
                    RichText::new(
                        tr("Messages and screenshots go through Telegram's servers. Private mode applies to screenshots."),
                    )
                    .size(12.0)
                    .color(pal.faint),
                );
            });
        });
    }

    fn overlay_section(&mut self, ui: &mut Ui, pal: &Palette) {
        section(ui, pal, tr("Overlay"));
        let o = &mut self.draft.overlay;
        card(ui, pal, |ui| {
            row(ui, pal, tr("Colors"), |ui| {
                for (name, field) in [(tr("Background"), &mut o.background), (tr("Text"), &mut o.text), (tr("Accent"), &mut o.accent)] {
                    let c = parse_hex_color(field).unwrap_or([0, 0, 0, 255]);
                    let mut col = Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]);
                    if egui::color_picker::color_edit_button_srgba(ui, &mut col, egui::color_picker::Alpha::OnlyBlend).changed() {
                        *field = to_hex_color(col.to_srgba_unmultiplied());
                    }
                    ui.label(RichText::new(name).size(12.5).color(pal.muted));
                    ui.add_space(6.0);
                }
            });
            row(ui, pal, tr("Label size"), |ui| {
                ui.add(egui::Slider::new(&mut o.font_size, 10.0..=32.0).suffix(" pt"));
            });
            row(ui, pal, tr("Marks stay for"), |ui| {
                ui.add(egui::Slider::new(&mut o.annotation_seconds, 1.0..=60.0).suffix(" s"));
            });
        });
    }

    fn skills_section(&mut self, ui: &mut Ui, pal: &Palette) {
        section(ui, pal, tr("Skills"));
        let stale = self.skills_read.is_none_or(|t| t.elapsed() > Duration::from_secs(2));
        if stale {
            self.reload_skills();
        }
        card(ui, pal, |ui| {
            row(ui, pal, tr("Skills"), |ui| {
                ui.checkbox(&mut self.draft.skills.enabled, tr("Let the agent use skills"));
            });
            ui.label(
                RichText::new(
                    tr("Playbooks the agent loads when a task matches (a folder with a SKILL.md). Only names and \
                     descriptions go into the prompt."),
                )
                .size(12.0)
                .color(pal.faint),
            );
            if self.skills.is_empty() {
                ui.label(RichText::new(tr("No skills installed.")).size(12.5).color(pal.muted));
            }
            let mut delete: Option<PathBuf> = None;
            let mut toggles: Vec<(String, bool)> = Vec::new();
            ui.add_enabled_ui(self.draft.skills.enabled, |ui| {
                for skill in &self.skills {
                    ui.push_id(&skill.dir, |ui| {
                        ui.horizontal(|ui| {
                            let mut on = !is_disabled(&self.draft.skills.disabled, skill);
                            if ui.checkbox(&mut on, RichText::new(&skill.name).size(13.5).color(pal.text)).changed() {
                                toggles.push((skill.name.clone(), on));
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if self.confirm_delete.as_ref() == Some(&skill.dir) {
                                    if ui.button(tr("Cancel")).clicked() {
                                        self.confirm_delete = None;
                                    }
                                    let del = egui::Button::new(RichText::new(tr("Delete")).color(pal.on_primary)).fill(pal.danger);
                                    if ui.add(del).clicked() {
                                        delete = Some(skill.dir.clone());
                                    }
                                } else if ui
                                    .small_button(tr("Delete…"))
                                    .on_hover_text(skill.dir.display().to_string())
                                    .clicked()
                                {
                                    self.confirm_delete = Some(skill.dir.clone());
                                }
                            });
                        });
                        if !skill.description.is_empty() {
                            ui.horizontal(|ui| {
                                ui.add_space(24.0);
                                ui.add(
                                    egui::Label::new(RichText::new(&skill.description).size(12.0).color(pal.muted)).wrap(),
                                );
                            });
                        }
                    });
                }
            });
            for (name, on) in toggles {
                let d = &mut self.draft.skills.disabled;
                d.retain(|n| !n.eq_ignore_ascii_case(&name));
                if !on {
                    d.push(name);
                }
            }
            if let Some(dir) = delete {
                self.confirm_delete = None;
                let name = self.skills.iter().find(|s| s.dir == dir).map(|s| s.name.clone()).unwrap_or_default();
                match skills::delete(&dir) {
                    Ok(()) => {
                        self.draft.skills.disabled.retain(|n| !n.eq_ignore_ascii_case(&name));
                        self.status = Some((trf("Deleted skill {}.", &[&name]), true));
                    }
                    Err(e) => self.status = Some((trf("Couldn't delete {}: {}", &[&name, &format!("{:#}", e)]), false)),
                }
                self.reload_skills();
            }

            ui.separator();
            if let Some(form) = self.new_skill.as_mut() {
                let mut done = false;
                row(ui, pal, tr("Name"), |ui| {
                    text(ui, &mut form.name, tr("e.g. expense-reports"), 260.0);
                });
                row(ui, pal, tr("When to use"), |ui| {
                    text(ui, &mut form.description, tr("Filing expense reports in Concur from receipts in Mail"), f32::INFINITY);
                });
                row(ui, pal, tr("Instructions"), |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut form.instructions)
                            .hint_text(tr("Step-by-step instructions in Markdown: where to go, what to click, what to check…"))
                            .font(body(13.0))
                            .desired_rows(7)
                            .desired_width(f32::INFINITY),
                    );
                });
                row(ui, pal, "", |ui| {
                    let ready = !form.name.trim().is_empty() && !form.description.trim().is_empty();
                    if ui.add_enabled(ready, egui::Button::new(tr("Create skill"))).clicked() {
                        match skills::create(&form.name, &form.description, &form.instructions) {
                            Ok(dir) => {
                                let name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                                self.status = Some((trf("Created skill {}.", &[&name]), true));
                                done = true;
                            }
                            Err(e) => self.status = Some((trf("Couldn't create the skill: {}", &[&format!("{:#}", e)]), false)),
                        }
                    }
                    if ui.button(tr("Cancel")).clicked() {
                        done = true;
                    }
                });
                if done {
                    self.new_skill = None;
                    self.reload_skills();
                }
            }
            row(ui, pal, tr("Import"), |ui| {
                text(ui, &mut self.skill_import, tr("Path to a skill folder or a .md file"), 300.0);
                if ui.add_enabled(!self.skill_import.trim().is_empty(), egui::Button::new(tr("Import"))).clicked() {
                    match skills::import(&self.skill_import) {
                        Ok(name) => {
                            self.status = Some((trf("Imported skill {}.", &[&name]), true));
                            self.skill_import.clear();
                        }
                        Err(e) => self.status = Some((trf("Couldn't import: {}", &[&format!("{:#}", e)]), false)),
                    }
                    self.reload_skills();
                }
            });
            row(ui, pal, "", |ui| {
                if self.new_skill.is_none() && ui.button(tr("New skill")).clicked() {
                    self.new_skill = Some(NewSkill::default());
                }
                if ui.button(tr("Open skills folder")).on_hover_text(skills::root().display().to_string()).clicked() {
                    open_path(&skills::root());
                }
            });
        });
    }

    fn reload_skills(&mut self) {
        self.skills = skills::list_in(&skills::root(), &[]);
        self.skills_read = Some(Instant::now());
        if self.confirm_delete.as_ref().is_some_and(|d| !self.skills.iter().any(|s| &s.dir == d)) {
            self.confirm_delete = None;
        }
    }

    fn mcp_section(&mut self, ui: &mut Ui, pal: &Palette, shared: &Shared) {
        section(ui, pal, tr("MCP servers"));
        let live = shared.config.read().mcp.servers.clone();
        card(ui, pal, |ui| {
            ui.label(
                RichText::new(
                    tr("Tools from Model Context Protocol servers, offered to the agent and in chat. \
                     Changes connect when you press Save."),
                )
                .size(12.0)
                .color(pal.faint),
            );
            if self.draft.mcp.servers.is_empty() {
                ui.label(RichText::new(tr("No servers yet. Add one from the catalog below.")).size(12.5).color(pal.muted));
            }
            let mut remove: Option<usize> = None;
            let mut connecting = false;
            for (i, s) in self.draft.mcp.servers.iter_mut().enumerate() {
                ui.push_id(("mcp", i), |ui| {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut s.enabled, RichText::new(&s.name).size(13.5).color(pal.text));
                        let saved = live.iter().any(|l| l == s);
                        let (color, label, error) = if !s.enabled {
                            (pal.faint, tr("Off").to_string(), false)
                        } else if !saved {
                            (pal.warn, tr("Save to connect").to_string(), false)
                        } else {
                            match mcp::Hub::global().status(&s.name) {
                                None => (pal.faint, tr("Not connected").to_string(), false),
                                Some(ServerStatus::Connecting) => {
                                    connecting = true;
                                    (pal.warn, tr("Connecting…").to_string(), false)
                                }
                                Some(ServerStatus::Ready { tools }) => (
                                    pal.accent,
                                    trf("Ready · {} tool{}", &[&tools, &(if tools == 1 { "" } else { "s" })]),
                                    false,
                                ),
                                Some(ServerStatus::Error(e)) => (pal.danger, trf("Error: {}", &[&e]), true),
                            }
                        };
                        let (rect, _) = ui.allocate_exact_size(vec2(10.0, 10.0), egui::Sense::hover());
                        ui.painter().circle_filled(rect.center(), 4.0, color);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button(tr("Remove")).clicked() {
                                remove = Some(i);
                            }
                            if error && ui.small_button(tr("Reconnect")).clicked() {
                                mcp::Hub::global().restart(&s.name);
                            }
                            ui.add(
                                egui::Label::new(RichText::new(&label).size(12.0).color(if error { pal.danger } else { pal.muted }))
                                    .truncate(),
                            )
                            .on_hover_text(label.clone());
                        });
                    });
                    ui.horizontal(|ui| {
                        ui.add_space(24.0);
                        ui.add(egui::Label::new(RichText::new(server_summary(s)).size(11.5).color(pal.faint)).truncate());
                    });
                });
            }
            if connecting {
                ui.ctx().request_repaint_after(Duration::from_millis(250));
            }
            if let Some(i) = remove {
                let s = self.draft.mcp.servers.remove(i);
                self.status = Some((trf("Removed {}. Press Save to apply.", &[&s.name]), true));
            }
        });

        // One-click catalog.
        card(ui, pal, |ui| {
            ui.label(RichText::new(tr("Add from catalog")).size(13.5).color(pal.text));
            for p in mcp::PRESETS {
                ui.push_id(p.name, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width((ui.available_width() - 90.0).max(120.0));
                            ui.label(RichText::new(tr(p.title)).size(13.0).color(pal.text));
                            ui.add(egui::Label::new(RichText::new(tr(p.about)).size(12.0).color(pal.muted)).wrap());
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let added = self.draft.mcp.servers.iter().any(|s| s.name == p.name);
                            let label = if added { tr("Added") } else { tr("Add") };
                            if ui.add_enabled(!added, egui::Button::new(label)).clicked() {
                                self.draft.mcp.servers.push(p.config());
                                self.status = Some((trf("Added {}. Press Save to connect.", &[&p.title]), true));
                            }
                        });
                    });
                });
            }
        });

        // Custom server and JSON paste.
        card(ui, pal, |ui| {
            let f = &mut self.mcp_form;
            ui.horizontal(|ui| {
                if ui.selectable_label(f.custom_open, tr("Add custom server")).clicked() {
                    f.custom_open = !f.custom_open;
                }
                if ui.selectable_label(f.json_open, tr("Paste JSON")).clicked() {
                    f.json_open = !f.json_open;
                }
            });
            if f.custom_open {
                row(ui, pal, tr("Name"), |ui| {
                    text(ui, &mut f.name, tr("e.g. github"), 220.0);
                });
                row(ui, pal, tr("Type"), |ui| {
                    segmented(
                        ui,
                        pal,
                        &mut f.kind,
                        &[
                            (McpKind::Command, tr("Command"), tr("A local program that speaks MCP over stdio")),
                            (McpKind::Url, tr("URL"), tr("A remote server (streamable HTTP)")),
                        ],
                    );
                });
                match f.kind {
                    McpKind::Command => {
                        row(ui, pal, tr("Command"), |ui| {
                            text(ui, &mut f.command_line, "npx -y @modelcontextprotocol/server-github", f32::INFINITY);
                        });
                        row(ui, pal, tr("Environment"), |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut f.env)
                                    .hint_text(tr("KEY=VALUE, one per line (optional)"))
                                    .font(body(13.0))
                                    .desired_rows(2)
                                    .desired_width(f32::INFINITY),
                            );
                        });
                    }
                    McpKind::Url => {
                        row(ui, pal, tr("URL"), |ui| {
                            text(ui, &mut f.url, "https://example.com/mcp", f32::INFINITY);
                        });
                        row(ui, pal, tr("Headers"), |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut f.headers)
                                    .hint_text(tr("Authorization: Bearer …, one per line (optional)"))
                                    .font(body(13.0))
                                    .desired_rows(2)
                                    .desired_width(f32::INFINITY),
                            );
                        });
                    }
                }
                let mut result: Option<Result<McpServerConfig, String>> = None;
                row(ui, pal, "", |ui| {
                    if ui.button(tr("Add server")).clicked() {
                        result = Some(custom_server(f));
                    }
                });
                match result {
                    Some(Ok(server)) if self.draft.mcp.servers.iter().any(|s| s.name == server.name) => {
                        self.status = Some((trf("A server named {} already exists.", &[&server.name]), false));
                    }
                    Some(Ok(server)) => {
                        self.status = Some((trf("Added {}. Press Save to connect.", &[&server.name]), true));
                        self.draft.mcp.servers.push(server);
                        self.mcp_form = McpForm { custom_open: true, ..Default::default() };
                    }
                    Some(Err(e)) => self.status = Some((e, false)),
                    None => {}
                }
            }
            let f = &mut self.mcp_form;
            if f.json_open {
                ui.add(
                    egui::TextEdit::multiline(&mut f.json)
                        .hint_text("{\"mcpServers\": {\"name\": {\"command\": \"npx\", \"args\": [\"-y\", \"…\"]}}}")
                        .code_editor()
                        .desired_rows(5)
                        .desired_width(f32::INFINITY),
                );
                let mut added: Option<Result<Vec<McpServerConfig>, String>> = None;
                ui.horizontal(|ui| {
                    if ui.add_enabled(!f.json.trim().is_empty(), egui::Button::new(tr("Add servers"))).clicked() {
                        added = Some(mcp::parse_json_servers(&f.json).map_err(|e| format!("JSON: {e:#}")));
                    }
                    ui.label(RichText::new(tr("Claude Desktop / Cursor mcpServers format")).size(12.0).color(pal.faint));
                });
                match added {
                    Some(Ok(list)) => {
                        let (mut new, mut updated) = (0, 0);
                        for s in list {
                            if let Some(e) = self.draft.mcp.servers.iter_mut().find(|e| e.name == s.name) {
                                *e = s;
                                updated += 1;
                            } else {
                                self.draft.mcp.servers.push(s);
                                new += 1;
                            }
                        }
                        self.mcp_form.json.clear();
                        self.status = Some((trf("Added {}, updated {}. Press Save to connect.", &[&new, &updated]), true));
                    }
                    Some(Err(e)) => self.status = Some((e, false)),
                    None => {}
                }
            }
        });
    }

    fn usage_section(&mut self, ui: &mut Ui, pal: &Palette, shared: &Shared) {
        section(ui, pal, tr("Usage & privacy"));
        let hours = shared.ui.lock().usage_hours_this_week;
        let d = &mut self.draft;
        card(ui, pal, |ui| {
            row(ui, pal, tr("Weekly limit"), |ui| {
                ui.add(egui::DragValue::new(&mut d.usage.weekly_limit_hours).range(0.0..=168.0).speed(0.25).suffix(" h"));
                ui.label(
                    RichText::new(if d.usage.weekly_limit_hours > 0.0 {
                        trf("{} h used this week", &[&format!("{:.1}", hours)])
                    } else {
                        trf("no limit · {} h used this week", &[&format!("{:.1}", hours)])
                    })
                    .size(12.5)
                    .color(pal.muted),
                );
            });
            row(ui, pal, tr("Transcripts"), |ui| {
                ui.checkbox(&mut d.privacy.save_transcripts, tr("Keep text transcripts (needed for chat history)"));
                ui.checkbox(&mut d.privacy.private_mode, tr("Private mode: models see only the app in front"))
                    .on_hover_text(tr("Other apps' windows are blacked out in every frame sent to a model (the menu bar stays)."));
            });
            row(ui, pal, "", |ui| {
                ui.label(
                    RichText::new(tr("Screenshots, video and audio are never saved."))
                        .size(12.0)
                        .color(pal.faint),
                );
            });
            row(ui, pal, tr("Config file"), |ui| {
                ui.add(egui::Label::new(RichText::new(Config::path().display().to_string()).size(12.0).color(pal.faint)).truncate());
            });
        });
    }
}

// ----------------------------------------------------------------------
// Model fields (main, fastest and eyes share them)
// ----------------------------------------------------------------------

fn model_fields(
    ui: &mut Ui,
    pal: &Palette,
    m: &mut ModelConfig,
    salt: &str,
    new_key: &mut String,
    test: &Arc<parking_lot::Mutex<Test>>,
    status: &mut Option<(String, bool)>,
) {
    ui.push_id(salt, |ui| {
        row(ui, pal, "API", |ui| {
            segmented(
                ui,
                pal,
                &mut m.provider,
                &[
                    (Provider::Openai, tr("OpenAI-compatible"), tr("OpenAI, Ollama, vLLM, LM Studio, OpenRouter, Nebius, Groq, …")),
                    (Provider::Anthropic, "Anthropic", "Anthropic Messages API"),
                ],
            );
        });
        row(ui, pal, tr("Server URL"), |ui| {
            text(ui, &mut m.base_url, "https://api.example.com/v1", f32::INFINITY);
        });
        row(ui, pal, tr("Model"), |ui| {
            text(ui, &mut m.name, tr("model id"), f32::INFINITY);
        });
        row(ui, pal, "", |ui| {
            ui.checkbox(&mut m.vision, tr("Can see images"));
        });
        row(ui, pal, tr("Tool calls"), |ui| {
            segmented(
                ui,
                pal,
                &mut m.tool_protocol,
                &[
                    (ToolProtocol::Native, tr("Native"), tr("The server's function calling")),
                    (ToolProtocol::Hermes, tr("Hermes tags"), tr("<tool_call> tags in text; works with any model")),
                ],
            );
        });
        row(ui, pal, tr("Coordinates"), |ui| {
            segmented(
                ui,
                pal,
                &mut m.coordinate_space,
                &[
                    (CoordinateSpace::Image, tr("Pixels"), tr("Pixels of the image the model was sent (GPT, Claude, Kimi)")),
                    (CoordinateSpace::Normalized1000, tr("0–1000 grid"), "Qwen-VL, UI-TARS"),
                ],
            );
        });
        row(ui, pal, tr("Limits"), |ui| {
            ui.label(RichText::new(tr("max tokens")).size(12.5).color(pal.muted));
            ui.add(egui::DragValue::new(&mut m.max_tokens).range(64..=65_536).speed(16));
            ui.add_space(8.0);
            ui.label(RichText::new("temperature").size(12.5).color(pal.muted));
            ui.add(egui::DragValue::new(&mut m.temperature).range(0.0..=2.0).speed(0.01).max_decimals(2));
            ui.add_space(8.0);
            ui.label(RichText::new("timeout").size(12.5).color(pal.muted));
            ui.add(egui::DragValue::new(&mut m.timeout_secs).range(5..=900).suffix(" s"));
        });

        // Keys: where the key comes from, never the key itself.
        row(ui, pal, tr("API key"), |ui| {
            let src = key_source(m.api_key.as_deref(), &m.api_key_env, m.api_key_file.as_deref());
            ui.label(RichText::new(src).size(12.5).color(pal.muted));
        });
        row(ui, pal, tr("Key variable"), |ui| {
            text(ui, &mut m.api_key_env, "OPENAI_API_KEY", 260.0);
        });
        row(ui, pal, tr("Key file"), |ui| {
            opt_text(ui, &mut m.api_key_file, "~/.config/varvis/provider.key", f32::INFINITY);
        });
        row(ui, pal, tr("New key"), |ui| {
            ui.add(
                egui::TextEdit::singleline(new_key)
                    .password(true)
                    .hint_text(tr("Paste a new key"))
                    .desired_width(260.0),
            );
            if ui.add_enabled(!new_key.trim().is_empty(), egui::Button::new(tr("Save key"))).clicked() {
                match write_key_file(&m.base_url, new_key.trim()) {
                    Ok(display) => {
                        m.api_key_file = Some(display.clone());
                        m.api_key = None;
                        *status = Some((trf("Key written to {}. Press Save to use it.", &[&display]), true));
                    }
                    Err(e) => *status = Some((trf("Couldn't write the key: {}", &[&format!("{:#}", e)]), false)),
                }
                new_key.clear();
            }
        });
        row(ui, pal, "", |ui| {
            let running = matches!(*test.lock(), Test::Running);
            if ui.add_enabled(!running, egui::Button::new(tr("Test connection"))).clicked() {
                *test.lock() = Test::Running;
                let cfg = m.clone();
                let slot = test.clone();
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    let r = crate::llm::list_models(&cfg);
                    *slot.lock() = match r {
                        Ok(list) => Test::Ok(list.len()),
                        Err(e) => Test::Failed(format!("{e:#}")),
                    };
                    ctx.request_repaint();
                });
            }
            match &*test.lock() {
                Test::Idle => {}
                Test::Running => {
                    ui.spinner();
                }
                Test::Ok(n) => {
                    ui.label(RichText::new(trf("Connected · {} models", &[&n])).size(12.5).color(pal.accent_text));
                }
                Test::Failed(e) => {
                    ui.add(egui::Label::new(RichText::new(e).size(12.0).color(pal.danger)).wrap());
                }
            }
        });
    });
}

/// Where a key would come from, in words. Never includes the key.
fn key_source(inline: Option<&str>, env: &str, file: Option<&str>) -> String {
    if inline.is_some_and(|k| !k.is_empty()) {
        return tr("Stored in the config file").into();
    }
    if !env.is_empty() && std::env::var(env).is_ok_and(|k| !k.trim().is_empty()) {
        return trf("From the {} environment variable", &[&env]);
    }
    if let Some(f) = file.filter(|f| !f.trim().is_empty()) {
        let path = crate::config::expand_home(f);
        return match std::fs::read_to_string(&path) {
            Ok(k) if !k.trim().is_empty() => trf("From {}", &[&f]),
            Ok(_) => trf("{} is empty", &[&f]),
            Err(_) => trf("{} not found", &[&f]),
        };
    }
    tr("No key (fine for local servers)").into()
}

/// Write a key to `~/.config/varvis/<host>.key`, readable only by the
/// user. Returns the path as written in the config (with `~`).
pub(crate) fn write_key_file(base_url: &str, key: &str) -> anyhow::Result<String> {
    let host: String = host_of(base_url)
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '-' })
        .collect();
    let host = if host.trim_matches(['-', '.']).is_empty() { "provider".to_string() } else { host };
    let name = format!("{host}.key");
    let dir = dirs::home_dir().ok_or_else(|| anyhow::anyhow!(tr("no home folder")))?.join(".config/varvis");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(&name);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&path)?;
    std::io::Write::write_all(&mut f, key.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(format!("~/.config/varvis/{name}"))
}

// ----------------------------------------------------------------------
// Skills and MCP helpers
// ----------------------------------------------------------------------

fn is_disabled(disabled: &[String], skill: &skills::Skill) -> bool {
    let folder = skill.dir.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
    disabled.iter().any(|d| d.eq_ignore_ascii_case(&skill.name) || d.eq_ignore_ascii_case(&folder))
}

/// The server's command line or URL, for display. Values of env vars and
/// headers are never shown (they often hold keys).
fn server_summary(s: &McpServerConfig) -> String {
    let mut out = match (&s.command, &s.url) {
        (Some(cmd), _) => std::iter::once(cmd.as_str())
            .chain(s.args.iter().map(String::as_str))
            .map(|a| if a.is_empty() || a.contains(char::is_whitespace) { format!("\"{a}\"") } else { a.to_string() })
            .collect::<Vec<_>>()
            .join(" "),
        (None, Some(url)) => url.clone(),
        (None, None) => tr("no command or URL").into(),
    };
    let keys: Vec<&str> = s.env.keys().chain(s.headers.keys()).map(String::as_str).collect();
    if !keys.is_empty() {
        out.push_str(&format!("  ·  {}", keys.join(", ")));
    }
    out
}

/// Build a server from the "Add custom server" form.
fn custom_server(f: &McpForm) -> Result<McpServerConfig, String> {
    let name = f.name.trim();
    if name.is_empty() {
        return Err(tr("Give the server a name.").into());
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(tr("Server names may use letters, digits, - and _ only.").into());
    }
    let mut s = McpServerConfig { name: name.to_string(), ..Default::default() };
    match f.kind {
        McpKind::Command => {
            let mut words = split_command_line(&f.command_line)?.into_iter();
            s.command = Some(words.next().ok_or(tr("Enter the command that starts the server."))?);
            s.args = words.collect();
            s.env = parse_pairs(&f.env, '=', "KEY=VALUE")?;
        }
        McpKind::Url => {
            let url = f.url.trim();
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err(tr("The URL must start with http:// or https://").into());
            }
            s.url = Some(url.to_string());
            s.headers = parse_pairs(&f.headers, ':', "Name: value")?;
        }
    }
    Ok(s)
}

/// Split a command line into words like a shell: whitespace separates,
/// 'single quotes' are literal, "double quotes" allow \" and \\, and a
/// backslash outside quotes escapes the next character.
fn split_command_line(line: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut chars = line.trim().chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(x) => cur.push(x),
                        None => return Err(tr("Unclosed ' in the command.").into()),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(x @ ('"' | '\\' | '$' | '`')) => cur.push(x),
                            Some(x) => {
                                cur.push('\\');
                                cur.push(x);
                            }
                            None => return Err(tr("Unclosed \" in the command.").into()),
                        },
                        Some(x) => cur.push(x),
                        None => return Err(tr("Unclosed \" in the command.").into()),
                    }
                }
            }
            '\\' => {
                in_word = true;
                if let Some(x) = chars.next() {
                    cur.push(x);
                }
            }
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                cur.push(c);
            }
        }
    }
    if in_word {
        words.push(cur);
    }
    Ok(words)
}

/// `KEY=VALUE` (or `Name: value`) lines into a map; blank lines and `#`
/// comments are skipped.
fn parse_pairs(text: &str, sep: char, form: &str) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let line = line.strip_prefix("export ").unwrap_or(line);
        let (k, v) = line.split_once(sep).ok_or_else(|| trf("Write each line as {}: {}", &[&form, &format!("{:?}", line)]))?;
        let k = k.trim();
        if k.is_empty() {
            return Err(trf("Missing name in {}", &[&format!("{:?}", line)]));
        }
        let v = v.trim();
        let v = v
            .strip_prefix('"')
            .and_then(|x| x.strip_suffix('"'))
            .or_else(|| v.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')))
            .unwrap_or(v);
        out.insert(k.to_string(), v.to_string());
    }
    Ok(out)
}

fn validate(c: &Config) -> Result<(), String> {
    let mut models = vec![(tr("Model"), &c.model)];
    if let Some(m) = &c.fastest_model {
        models.push((tr("Fastest model"), m));
    }
    if let Some(m) = &c.eyes {
        models.push((tr("Eyes"), m));
    }
    for (what, m) in models {
        if !(m.base_url.starts_with("http://") || m.base_url.starts_with("https://")) {
            return Err(trf("{}: the server URL must start with http:// or https://", &[&what]));
        }
        if m.name.trim().is_empty() {
            return Err(trf("{}: enter a model name", &[&what]));
        }
    }
    if c.voice.enabled && c.voice.engine == SpeechEngine::Api && !c.voice.base_url.starts_with("http") {
        return Err(tr("Voice: the server URL must start with http:// or https://").into());
    }
    for (name, v) in [("background", &c.overlay.background), ("text", &c.overlay.text), ("accent", &c.overlay.accent)] {
        if parse_hex_color(v).is_none() {
            return Err(trf("Overlay {} color must look like #RRGGBB or #RRGGBBAA", &[&name]));
        }
    }
    if crate::watch::Hotkey::parse(&c.behavior.hotkey).is_none() {
        return Err(tr("Shortcut: use a form like cmd+shift+space").into());
    }
    let mut names = std::collections::HashSet::new();
    for s in &c.mcp.servers {
        if s.name.trim().is_empty() {
            return Err(tr("MCP: every server needs a name").into());
        }
        if !names.insert(s.name.as_str()) {
            return Err(trf("MCP: two servers are named {}", &[&s.name]));
        }
        match (&s.command, &s.url) {
            (Some(cmd), _) if !cmd.trim().is_empty() => {}
            (_, Some(url)) if url.starts_with("http://") || url.starts_with("https://") => {}
            (_, Some(_)) => return Err(trf("MCP {}: the URL must start with http:// or https://", &[&s.name])),
            _ => return Err(trf("MCP {}: give a command or a URL", &[&s.name])),
        }
    }
    Ok(())
}

// ----------------------------------------------------------------------
// Layout helpers
// ----------------------------------------------------------------------

fn column(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let avail = ui.available_width();
    let w = avail.min(COLUMN);
    let pad = ((avail - w) / 2.0).max(20.0);
    ui.horizontal_top(|ui| {
        ui.add_space(pad);
        ui.vertical(|ui| {
            ui.set_width(w.min(avail - 2.0 * pad));
            add(ui);
        });
    });
}

fn card(ui: &mut Ui, pal: &Palette, add: impl FnOnce(&mut Ui)) {
    Frame::NONE
        .fill(pal.surface)
        .stroke(Stroke::new(1.0, pal.surface_stroke))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            add(ui);
        });
    ui.add_space(6.0);
}

fn row(ui: &mut Ui, pal: &Palette, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(LABEL_W, 26.0), Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_size(vec2(LABEL_W, 26.0));
            ui.label(RichText::new(label).size(13.0).color(pal.muted));
        });
        add(ui);
    });
}

/// A QR code of `data`, `size` points square, dark on white with the
/// quiet zone scanners need.
fn qr(ui: &mut Ui, data: &str, size: f32) {
    let Ok(code) = qrcode::QrCode::new(data.as_bytes()) else {
        ui.label(tr("(link too long for a QR code)"));
        return;
    };
    let n = code.width();
    let colors = code.to_colors();
    let quiet = 4;
    let cell = size / (n + 2 * quiet) as f32;
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, Color32::WHITE);
    for (i, c) in colors.iter().enumerate() {
        if *c == qrcode::Color::Dark {
            let (x, y) = ((i % n + quiet) as f32, (i / n + quiet) as f32);
            let min = rect.min + vec2(x * cell, y * cell);
            // A hair of overlap so no seams show between modules.
            painter.rect_filled(egui::Rect::from_min_size(min, vec2(cell + 0.3, cell + 0.3)), 0.0, Color32::BLACK);
        }
    }
}

fn text(ui: &mut Ui, value: &mut String, hint: &str, width: f32) {
    ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(hint.to_string())
            .font(body(13.5))
            .desired_width(width)
            .margin(Margin::symmetric(8, 5)),
    );
}

fn opt_text(ui: &mut Ui, value: &mut Option<String>, hint: &str, width: f32) {
    let mut s = value.clone().unwrap_or_default();
    text(ui, &mut s, hint, width);
    *value = (!s.trim().is_empty()).then_some(s);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_source_never_leaks_key() {
        let s = key_source(Some("sk-secret"), "X", None);
        assert!(!s.contains("sk-secret"));
        assert_eq!(key_source(None, "VARVIS_TEST_UNSET_VAR", None), "No key (fine for local servers)");
    }

    #[test]
    fn validation() {
        let mut c = Config::default();
        assert!(validate(&c).is_ok());
        c.model.base_url = "localhost:1234".into();
        assert!(validate(&c).is_err());
        c.model.base_url = "http://localhost:1234/v1".into();
        c.overlay.accent = "blue".into();
        assert!(validate(&c).is_err());
        c.overlay.accent = "#3B82F6".into();
        assert!(validate(&c).is_ok());
        c.mcp.servers.push(McpServerConfig { name: "a".into(), url: Some("ftp://x".into()), ..Default::default() });
        assert!(validate(&c).is_err());
        c.mcp.servers[0].url = Some("https://x.dev/mcp".into());
        assert!(validate(&c).is_ok());
        c.mcp.servers.push(McpServerConfig { name: "a".into(), command: Some("npx".into()), ..Default::default() });
        assert!(validate(&c).is_err());
    }

    #[test]
    fn splits_command_lines() {
        let s = |l: &str| split_command_line(l).unwrap();
        assert_eq!(s("npx -y @playwright/mcp@latest"), ["npx", "-y", "@playwright/mcp@latest"]);
        assert_eq!(s("  uvx   tool  "), ["uvx", "tool"]);
        assert_eq!(s(r#"node "/Users/me/My Server/index.js" --flag='a b'"#), ["node", "/Users/me/My Server/index.js", "--flag=a b"]);
        assert_eq!(s(r#"cmd "say \"hi\"" 'it''s' a\ b"#), ["cmd", "say \"hi\"", "its", "a b"]);
        assert_eq!(s(r#"x "" y"#), ["x", "", "y"]);
        assert!(s("").is_empty());
        assert!(split_command_line("echo 'oops").is_err());
        assert!(split_command_line("echo \"oops").is_err());
    }

    #[test]
    fn custom_server_form() {
        let f = McpForm {
            name: "gh".into(),
            command_line: "npx -y @modelcontextprotocol/server-github".into(),
            env: "GITHUB_TOKEN=abc\n\n# comment\nexport OTHER=\"x y\"".into(),
            ..Default::default()
        };
        let s = custom_server(&f).unwrap();
        assert_eq!(s.command.as_deref(), Some("npx"));
        assert_eq!(s.args, ["-y", "@modelcontextprotocol/server-github"]);
        assert_eq!(s.env["GITHUB_TOKEN"], "abc");
        assert_eq!(s.env["OTHER"], "x y");
        assert!(!server_summary(&s).contains("abc"));

        let f = McpForm {
            name: "remote".into(),
            kind: McpKind::Url,
            url: "https://mcp.example.com/mcp".into(),
            headers: "Authorization: Bearer t0k:en".into(),
            ..Default::default()
        };
        let s = custom_server(&f).unwrap();
        assert_eq!(s.headers["Authorization"], "Bearer t0k:en");
        assert!(custom_server(&McpForm { name: "bad name".into(), ..Default::default() }).is_err());
        assert!(custom_server(&McpForm { name: "x".into(), env: "NOEQUALS".into(), command_line: "a".into(), ..Default::default() }).is_err());
    }
}

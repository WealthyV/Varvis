//! The hand of a full-duplex call: a list of moves, done one right after
//! another. The model is asked once for what would else be a round each, and
//! between two moves nobody waits for it: the hand finds a control by its name
//! as soon as it is on screen, and stops at the first move that doesn't work.

use super::duplex::Talk;
use super::{Agent, AgentCmd, live};
use crate::ax;
use crate::llm::{ToolCall, ToolSpec};
use crate::realtime::Input;
use crossbeam_channel::Sender;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub(super) const TOOL: &str = "hand";

/// How long a control may take to appear.
const APPEARS: Duration = Duration::from_millis(3500);
const WAIT_FOR: Duration = Duration::from_secs(12);
/// Where the model pointed on the picture it had. For the first move that is
/// the screen as it is; later in a list the name gets a moment to appear.
const NAME_FIRST: Duration = Duration::from_millis(700);
/// A screen that hasn't changed for so long isn't loading anything.
const STILL: Duration = Duration::from_millis(2500);
const LOOK_EVERY: Duration = Duration::from_millis(80);
/// A page takes in a click or a key before the next one.
const BREATH: Duration = Duration::from_millis(120);
/// Controls named to the model when it asked for one that isn't there.
const MOST_NAMES: usize = 40;

pub(super) fn spec() -> ToolSpec {
    ToolSpec {
        name: TOOL,
        description: "Work the mouse and keyboard: a list of moves, done in order without a pause. Put in everything you can already foresee. wait_for is only for something that takes long, like a search; clicks wait for their control by themselves.",
        parameters: json!({"type": "object", "properties": {"moves": {
            "type": "array",
            "items": {"type": "object", "properties": {
                "do": {"type": "string", "enum": ["open_app", "open_url", "click", "double_click", "right_click", "type", "key", "scroll", "wait_for"]},
                "on": {"type": "string", "description": "open_app: the app. open_url: the address. click, wait_for: the label exactly as on screen"},
                "text": {"type": "string", "description": "type: what to type, where the cursor is. key: one chord, like enter, tab or cmd+n. scroll: down or up"},
                "x": {"type": "number"},
                "y": {"type": "number"},
                "sensitive": {"type": "boolean", "description": "It sends, posts, submits, pays, shares or deletes for good"},
                "reason": {"type": "string", "description": "If sensitive: what it does"}
            }, "required": ["do"]}
        }}, "required": ["moves"]}),
    }
}

/// The moves as calls of the tools that do them. An error names the move
/// that can't be read.
fn calls(args: &Value) -> Result<Vec<(String, ToolCall)>, String> {
    let moves = match &args["moves"] {
        Value::Array(m) => m.clone(),
        // One move without its list.
        Value::Object(_) => vec![args["moves"].clone()],
        _ => return Err("give `moves`, a list".into()),
    };
    if moves.is_empty() {
        return Err("the list of moves is empty".into());
    }
    moves.iter().enumerate().map(|(n, m)| call(m).ok_or_else(|| format!("move {} can't be read: {m}", n + 1))).collect()
}

fn call(m: &Value) -> Option<(String, ToolCall)> {
    let text = |k: &str| m[k].as_str().map(str::trim).filter(|t| !t.is_empty());
    let number = |k: &str| m[k].as_f64().or_else(|| m[k].as_str()?.trim().parse().ok());
    let kind = text("do")?;
    let (on, at) = (text("on"), number("x").zip(number("y")));
    let (name, mut args, said) = match kind {
        "open_app" => ("open_app", json!({"name": on?}), on?.to_string()),
        "open_url" => ("open_url", json!({"url": on?}), on?.to_string()),
        "click" | "double_click" | "right_click" => {
            let mut args = json!({});
            if let Some(on) = on {
                args["target"] = json!(on);
            }
            if let Some((x, y)) = at {
                (args["x"], args["y"]) = (json!(x), json!(y));
            }
            if on.is_none() && at.is_none() {
                return None;
            }
            let name = if kind == "click" { "click" } else if kind == "double_click" { "double_click" } else { "right_click" };
            (name, args, on.map_or_else(|| format!("{:?}", at.unwrap_or_default()), str::to_string))
        }
        // Not trimmed: a space or a line break can be meant.
        "type" => ("type_text", json!({"text": m["text"].as_str()?}), live::clip(m["text"].as_str()?, 40)),
        "key" => ("key", json!({"combo": text("text").or(on)?}), text("text").or(on)?.to_string()),
        "scroll" => {
            let up = text("text").or(on).is_some_and(|t| t.eq_ignore_ascii_case("up"));
            let (x, y) = at.unwrap_or((500.0, 500.0));
            ("scroll", json!({"x": x, "y": y, "dy": if up { 10 } else { -10 }}), if up { "up" } else { "down" }.into())
        }
        "wait_for" => ("wait_for", json!({"target": on?}), on?.to_string()),
        _ => return None,
    };
    for k in ["sensitive", "reason"] {
        if !m[k].is_null() {
            args[k] = m[k].clone();
        }
    }
    Some((format!("{kind} \u{201c}{said}\u{201d}"), ToolCall { id: String::new(), name: name.into(), args }))
}

/// What the model is told: what was done, where it stopped and what is left.
#[derive(Default)]
struct Report {
    done: Vec<String>,
    stopped: Option<String>,
    left: usize,
    front: Option<String>,
    /// The picture is of another display than before.
    moved: bool,
}

impl Report {
    fn text(&self) -> String {
        let mut out = if self.done.is_empty() { "nothing was done".to_string() } else { format!("done: {}", self.done.join("; ")) };
        if let Some(why) = &self.stopped {
            out.push_str(&format!(". Stopped there: {why}"));
            if self.left > 0 {
                out.push_str(&format!(". The {} moves after it were not done", self.left));
            }
        }
        out.push_str(". The picture shows the screen now.");
        if self.moved {
            out.push_str(" It is another display than before: the window is there.");
        }
        if let Some(front) = &self.front {
            out.push_str(&format!(" It is of \u{201c}{front}\u{201d}: names are looked for there."));
        }
        out
    }
}

impl Agent {
    pub(super) fn hand(&mut self, call: &ToolCall, talk: &Talk, tx: &Sender<Input>) -> String {
        let moves = match calls(&call.args) {
            Ok(m) => m,
            Err(why) => return format!("nothing was done: {why}"),
        };
        let count = moves.len();
        let began = Instant::now();
        let mut report = Report::default();
        let mut last = began;
        let mut before = self.feed.latest();
        for (n, (what, step)) in moves.iter().enumerate() {
            report.left = count - n - 1;
            if let Some(why) = self.interrupted(talk) {
                (report.stopped, report.left) = (Some(why.into()), count - n);
                break;
            }
            let t = Instant::now();
            let result = self.make_move(step, n == 0);
            last = Instant::now();
            log::info!("hand: {} of {count}: {what} -> {} in {} ms", n + 1, live::clip(&result, 160), t.elapsed().as_millis());
            // Done already a moment ago is as good as done.
            let to_app = result.starts_with(super::TYPED_TO_APP);
            if !to_app && !result.starts_with("ok") && !result.starts_with("skipped") {
                report.stopped = Some(format!("at {what}: {result}"));
                break;
            }
            // What the click really landed on, when that isn't what was asked.
            report.done.push(match result.strip_prefix("ok; ") {
                Some(how) if step.name.ends_with("click") => format!("{what} ({how})"),
                _ if to_app => format!("{what} (no text box had the cursor: the keys went to the app)"),
                _ => what.clone(),
            });
            // The window may be on another display: work there, and look there.
            if self.follow_window(step) {
                report.moved = true;
                before = self.feed.latest();
                // A point is on the picture the model had, not on this one.
                if let Some((next, _)) = moves.get(n + 1).filter(|(_, m)| !m.args["target"].is_string() && m.args["x"].is_number() && m.name != "scroll") {
                    report.stopped = Some(format!("before {next}: the window is on another display, so the points are different there"));
                    report.left = count - n - 1;
                    break;
                }
            }
            if n + 1 == count {
                break;
            }
            let opens = matches!(step.name.as_str(), "open_app" | "open_url");
            // Something new has to be there before keys can go into it;
            // for a click, the next move waits for its own control.
            if opens && !moves[n + 1].1.args["target"].is_string() {
                if let Some(b) = &before {
                    self.feed.wait_reaction(b, t, live::CHANGE_MIN, Duration::from_millis(4000), Duration::from_millis(400));
                }
            } else {
                std::thread::sleep(BREATH);
            }
            if opens {
                before = self.feed.latest();
            }
        }
        // The screen after the last move goes ahead of the report.
        let changed = match &before {
            Some(b) => self.feed.wait_reaction(b, last, live::CHANGE_MIN, Duration::from_millis(1500), Duration::from_millis(350)).0,
            None => self.feed.wait_settled(last, Duration::from_millis(800)),
        };
        if let Some(f) = changed.or_else(|| self.feed.latest()) {
            self.frame_size = (f.width, f.height);
            talk.showed(f.captured);
            let _ = tx.send(Input::Frame(f.jpeg.to_vec()));
        }
        log::info!("hand: {} of {count} moves in {} ms", report.done.len(), began.elapsed().as_millis());
        report.front = ax::screen_key(Some(self.middle()));
        report.text()
    }

    /// After opening something: that app is worked in from now on, on the
    /// display its window is on. Its window may take a moment to come forward.
    /// Not after other moves: the user may be using another app meanwhile, and
    /// what is in front then is theirs.
    fn follow_window(&mut self, step: &ToolCall) -> bool {
        let opened = |front: &str| match step.name.as_str() {
            "open_app" => crate::apps::same_app(front, &crate::apps::bundle_name(step.args["name"].as_str().unwrap_or(""))),
            _ => crate::apps::is_browser(front),
        };
        if !matches!(step.name.as_str(), "open_app" | "open_url") {
            return false;
        }
        let until = Instant::now() + Duration::from_millis(1500);
        let front = loop {
            match crate::apps::front().filter(|f| opened(f)) {
                Some(f) => break Some(f),
                None if Instant::now() >= until => break None,
                None => std::thread::sleep(LOOK_EVERY),
            }
        };
        let Some(front) = front else { return false };
        self.works_in = Some(front);
        if !follow_front() {
            return false;
        }
        let since = Instant::now();
        while self.feed.latest().is_none_or(|f| f.captured < since) && since.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(LOOK_EVERY);
        }
        true
    }

    /// Why the list ends here, if the user has said or written something
    /// that changes it.
    fn interrupted(&mut self, talk: &Talk) -> Option<&'static str> {
        while let Ok(cmd) = self.rx.try_recv() {
            match cmd {
                AgentCmd::Message(t) | AgentCmd::Chat(t) | AgentCmd::FromApp(t) => self.pending.push(t),
                AgentCmd::Stop => self.shared.request_stop(),
                AgentCmd::Live(false) => self.hangup = true,
                _ => {}
            }
        }
        if self.hangup || !self.pending.is_empty() {
            return Some("the user has written something new");
        }
        if self.shared.stop_requested() || talk.is_halted() {
            Some("the user said stop. Do nothing more until they ask for something")
        } else if self.shared.voice_paused.load(std::sync::atomic::Ordering::SeqCst) || talk.is_paused() {
            Some("the user said to wait. Go on from here when they say so")
        } else {
            None
        }
    }

    /// One move. "ok…" when it was made.
    fn make_move(&mut self, step: &ToolCall, first: bool) -> String {
        let target = step.args["target"].as_str().unwrap_or("").to_string();
        let mut step = step.clone();
        if !target.is_empty() {
            let limit = if step.name == "wait_for" { WAIT_FOR } else { APPEARS };
            let at = step.args["x"].as_f64().zip(step.args["y"].as_f64());
            let point = at.map(|(x, y)| (self.to_screen(x, y), if first { Duration::ZERO } else { NAME_FIRST }));
            let found = self.wait_for(&target, limit, point);
            if step.name == "wait_for" {
                return if found.is_some() { "ok".into() } else { self.not_there(&target) };
            }
            match (found, at) {
                // By name: the point the model saw may have moved since.
                (Some(true), _) => {
                    if let Some(o) = step.args.as_object_mut() {
                        o.remove("x");
                        o.remove("y");
                    }
                }
                // Several have that name, or none: the point decides.
                (_, Some(_)) => {}
                (Some(false), None) => {
                    return format!("several things are called \u{201c}{target}\u{201d}: give x and y of the one you mean as well");
                }
                (None, None) => return self.not_there(&target),
            }
        }
        self.shared.takeover.store(false, std::sync::atomic::Ordering::SeqCst);
        // Keys go to the app in front. The user may have gone to another one
        // meanwhile; what is typed for this one must not land there.
        if matches!(step.name.as_str(), "type_text" | "key")
            && let Some(app) = self.works_in.clone()
            && !crate::apps::front().is_some_and(|f| crate::apps::same_app(&f, &app))
        {
            log::info!("hand: bringing {app} back in front before the keys");
            // The system lets a background app hand over the front only by
            // opening the other one.
            let back = (crate::apps::activate(&app) || super::open_app(&app).is_ok())
                && crate::apps::wait_front(&app, Duration::from_millis(1500)).is_some_and(|f| crate::apps::same_app(&f, &app));
            if !back {
                return format!("not typed: {app} could not be brought to the front. Click into it first");
            }
        }
        let result = self.execute(&step).0;
        // A click takes the work to the app it lands in.
        if step.name.ends_with("click") && result.starts_with("ok") {
            std::thread::sleep(Duration::from_millis(60));
            if let Some(app) = self.last_clicked.and_then(|(x, y)| ax::app_at((x as f64, y as f64))) {
                self.works_in = Some(app);
            }
        }
        result
    }

    /// Wait until something on screen has this name: Some(true) for one,
    /// Some(false) for several, or when the control at `point` has to do: the
    /// model reads "\u{d7}" where the app says "multiply".
    fn wait_for(&self, target: &str, limit: Duration, point: Option<((i32, i32), Duration)>) -> Option<bool> {
        let began = Instant::now();
        let until = began + limit;
        let mut blind_checked = false;
        loop {
            if self.find_named(target).is_ok() {
                return Some(true);
            }
            // A window that names nothing won't name this either: show it.
            if began.elapsed() > Duration::from_secs(3) && !blind_checked {
                blind_checked = true;
                if ax::named_on_screen(Some(self.middle())).is_empty() {
                    return None;
                }
            }
            let (w, h) = self.display();
            let here: Vec<_> =
                ax::labelled_near(self.middle(), 0.0, target).into_iter().filter(|e| ax::on_display(e, (w, h))).collect();
            if ax::best_named(target, &here).1.len() > 1 {
                return Some(false);
            }
            if let Some(((x, y), after)) = point
                && began.elapsed() >= after
                && ax::element_at(x as f64, y as f64).is_some_and(|e| ax::actionable(&e.role) && !e.label.trim().is_empty())
            {
                return Some(false);
            }
            // The screen has come to rest without it: nothing more will come.
            let still = self.feed.latest().is_some_and(|f| f.captured.elapsed() > STILL);
            if still && began.elapsed() > STILL {
                return None;
            }
            if Instant::now() >= until || self.shared.stop_requested() {
                return None;
            }
            std::thread::sleep(LOOK_EVERY);
        }
    }

    /// The names that are there, so the next try needn't guess.
    fn not_there(&self, target: &str) -> String {
        let display = self.display();
        let mut names: Vec<String> = Vec::new();
        for e in ax::named_on_screen(Some(self.middle())) {
            let name = live::clip(e.label.trim(), 40);
            if ax::actionable(&e.role) && !name.is_empty() && ax::on_display(&e, display) && !names.contains(&name) {
                names.push(name);
                if names.len() == MOST_NAMES {
                    break;
                }
            }
        }
        let there = if names.is_empty() { "nothing there gives its name: if it is in another app, open that app first; else aim with x and y".into() } else { format!("these are there: {}", names.join(" | ")) };
        format!("nothing is called \u{201c}{target}\u{201d}; {there}")
    }
}

/// Work on the display with the front window. Our own windows don't count.
pub(super) fn follow_front() -> bool {
    if crate::apps::front().is_none_or(|f| crate::apps::same_app(&f, "Varvis")) {
        return false;
    }
    ax::front_frame().is_some_and(|(x, y, w, h)| crate::screens::follow((x + w / 2.0, y + h / 2.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_becomes_calls_in_order() {
        let list = calls(&json!({"moves": [
            {"do": "open_url", "on": "https://a.example"},
            {"do": "click", "on": "Where to?"},
            {"do": "type", "text": " Tokyo "},
            {"do": "key", "text": "enter"},
            {"do": "click", "x": "500", "y": 20},
            {"do": "scroll", "text": "up"},
            {"do": "click", "on": "Send", "sensitive": true, "reason": "sends it"},
        ]}))
        .unwrap();
        let names: Vec<_> = list.iter().map(|(_, c)| c.name.as_str()).collect();
        assert_eq!(names, ["open_url", "click", "type_text", "key", "click", "scroll", "click"]);
        assert_eq!(list[2].1.args["text"], " Tokyo ", "typed as given");
        assert_eq!((&list[4].1.args["x"], &list[4].1.args["y"]), (&json!(500.0), &json!(20.0)));
        assert_eq!(list[5].1.args["dy"], 10);
        assert_eq!(list[6].1.args["sensitive"], true, "the guard still sees it");
        // Every one is a call the tools take.
        for (what, c) in &list {
            assert!(crate::tools::parse(c).is_ok(), "{what}");
        }
    }

    #[test]
    fn a_list_that_cannot_be_read_does_nothing() {
        assert!(calls(&json!({})).is_err() && calls(&json!({"moves": []})).is_err());
        let e = calls(&json!({"moves": [{"do": "key", "text": "enter"}, {"do": "click"}]})).unwrap_err();
        assert!(e.contains("move 2"), "{e}");
        assert_eq!(calls(&json!({"moves": {"do": "key", "text": "enter"}})).unwrap().len(), 1);
    }

    #[test]
    fn the_report_says_where_it_stopped() {
        let r = Report { done: vec!["click \u{201c}A\u{201d}".into()], stopped: Some("at click \u{201c}B\u{201d}: nothing is called that".into()), left: 3, ..Default::default() };
        let t = r.text();
        assert!(t.contains("done: click") && t.contains("Stopped there") && t.contains("3 moves after it were not done"), "{t}");
        assert!(!Report { done: vec!["x".into()], ..Default::default() }.text().contains("Stopped"));
    }
}

//! GPT Live protocol over a WebSocket, for any server that speaks it.
//!
//! `session.start` opens the session (`session.started` confirms). Sound
//! streams both ways at 24 kHz PCM16 and the server decides who speaks. A
//! second model behind the same connection calls the tools: its events
//! arrive wrapped in `response.event`, and the client answers with a
//! `function_call_output` item and `response.create`. The screen goes in
//! `session.input_image.append`. That picture goes with what the user says
//! next, not with the model's own next step, so a tool result carries the
//! newest picture itself.

use super::{Event, Input, Output, Protocol, b64, base64_to_pcm16};
use crate::config::RealtimeConfig;
use crate::llm::{ToolCall, ToolSpec};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use tungstenite::client::IntoClientRequest;
use tungstenite::handshake::client::Request;
use tungstenite::http::HeaderValue;

pub const RATE: u32 = 24_000;
/// Transcripts come in pieces with no mark after the last one. The user's
/// come all at once, the model's as they are spoken.
const USER_PAUSE: Duration = Duration::from_millis(250);
const MODEL_PAUSE: Duration = Duration::from_millis(1200);

/// A server that talks and listens at once streams sound all the time, mostly
/// silence. Only the voice counts as the model speaking, so silence is left
/// out: the speaker is silent without it. The pauses inside speech stay.
#[derive(Default)]
struct Hush {
    /// Silent samples since the last voice; None before the first.
    quiet: Option<usize>,
}

impl Hush {
    /// About -60 dB, below anything one would hear.
    const FLOOR: u16 = 32;
    const PAUSE: usize = RATE as usize / 5;

    fn admits(&mut self, pcm: &[i16]) -> bool {
        if pcm.iter().any(|s| s.unsigned_abs() > Self::FLOOR) {
            self.quiet = Some(0);
            return true;
        }
        let Some(quiet) = &mut self.quiet else { return false };
        *quiet = quiet.saturating_add(pcm.len());
        *quiet <= Self::PAUSE
    }
}

/// The pieces of one utterance.
#[derive(Default)]
struct Utterance {
    text: String,
    at: Option<Instant>,
}

impl Utterance {
    fn add(&mut self, piece: &str) {
        self.text.push_str(piece);
        self.at = Some(Instant::now());
    }
    fn finish(&mut self) -> Option<String> {
        self.at = None;
        Some(std::mem::take(&mut self.text)).filter(|t| !t.trim().is_empty())
    }
    fn paused(&self, long: Duration) -> bool {
        self.at.is_some_and(|t| t.elapsed() >= long)
    }
}

pub struct Live {
    endpoint: String,
    key: String,
    session: Value,
    /// The model that calls tools is in the middle of a turn.
    responding: bool,
    /// Calls it is waiting on.
    pending: HashSet<String>,
    owes_turn: bool,
    /// The newest picture, until a tool result has carried it.
    screen: Option<String>,
    hush: Hush,
    /// What was said lately, for the session after this one.
    talk: std::collections::VecDeque<String>,
    user: Utterance,
    model: Utterance,
}

/// What the voice is told: who it is and which language to speak. How to work
/// the computer goes to the model that calls the tools. The protocol has no
/// field for the language, so the brief is written in the call's own where
/// there is a wording for it.
fn voice_brief(language: Option<&str>) -> String {
    match language {
        Some(l) if l.to_lowercase().starts_with("zh") => format!(
            "你是 Varvis，正在跟使用者語音通話，同時用工具替對方操作電腦。使用者說的是 {l}，全程用同一種語言回答。\
             口氣自然、句子簡短。對方要的是把事情做好，不用描述你在做什麼。"
        ),
        l => format!(
            "You are Varvis, on a voice call with the user while you work their computer for them with tools. \
             The user speaks {l}; speak {l} with them. Be natural and brief: they want it done, not described.",
            l = l.unwrap_or("English"),
        ),
    }
}

impl Live {
    pub fn new(cfg: &RealtimeConfig, key: String, system: &str, tools: &[ToolSpec]) -> Self {
        let set = |v: &Option<String>| v.clone().filter(|v| !v.trim().is_empty());
        let tools: Vec<Value> = tools
            .iter()
            .map(|t| json!({ "type": "function", "name": t.name, "description": t.description, "parameters": t.parameters }))
            .collect();
        let mut backend = json!({ "instructions": system, "tools": tools, "tool_choice": "auto", "parallel_tool_calls": false });
        let mut audio = json!({ "format": { "type": "audio/pcm", "rate": RATE } });
        if let Some(v) = set(&cfg.voice) {
            audio["output"] = json!({ "voice": v });
        }
        let mut session = json!({ "instructions": voice_brief(set(&cfg.language).as_deref()), "audio": audio, "input": [], "playback_clear": true });
        if let Some(m) = set(&cfg.model) {
            session["model"] = json!(m);
        }
        if let Some(m) = set(&cfg.delegate).or_else(|| set(&cfg.model)) {
            backend["model"] = json!(m);
        }
        session["delegation"] = json!({ "type": "responses", "responses": backend });
        Self {
            endpoint: cfg.endpoint.clone().unwrap_or_default().trim().to_string(),
            key,
            session,
            responding: false,
            pending: HashSet::new(),
            owes_turn: false,
            screen: None,
            hush: Hush::default(),
            talk: Default::default(),
            user: Utterance::default(),
            model: Utterance::default(),
        }
    }

    fn go_on(&mut self) -> Option<String> {
        if !self.owes_turn || self.responding || !self.pending.is_empty() {
            return None;
        }
        self.owes_turn = false;
        Some(json!({ "type": "response.create" }).to_string())
    }

    fn user_done(&mut self, ev: &mut Vec<Event>) {
        if let Some(text) = self.user.finish() {
            self.remember("User", &text);
            ev.push(Event::Out(Output::UserTranscript { text, done: true }));
        }
    }
    fn model_done(&mut self, ev: &mut Vec<Event>) {
        if let Some(text) = self.model.finish() {
            self.remember("You", &text);
            ev.push(Event::Out(Output::ModelTranscript { text, done: true }));
        }
    }

    fn remember(&mut self, who: &str, text: &str) {
        const LINES: usize = 16;
        self.talk.push_back(format!("{who}: {}", text.chars().take(300).collect::<String>()));
        if self.talk.len() > LINES {
            self.talk.pop_front();
        }
    }

    /// An event of the model that calls the tools.
    fn response(&mut self, v: &Value, ev: &mut Vec<Event>) {
        match v["type"].as_str().unwrap_or("") {
            "response.created" => self.responding = true,
            "response.output_item.done" if v["item"]["type"] == "function_call" => {
                let item = &v["item"];
                let (id, name) = (item["call_id"].as_str().unwrap_or(""), item["name"].as_str().unwrap_or(""));
                let raw = item["arguments"].as_str().unwrap_or("");
                let args = serde_json::from_str(raw).unwrap_or_else(|e| {
                    log::warn!("live: bad arguments for {name}: {e}");
                    json!({})
                });
                self.user_done(ev);
                self.pending.insert(id.into());
                ev.push(Event::Out(Output::ToolCall(ToolCall { id: id.into(), name: name.into(), args })));
            }
            "response.completed" | "response.done" | "response.failed" | "response.incomplete" => {
                self.responding = false;
                if let Some(why) = v.pointer("/response/error/message").and_then(Value::as_str) {
                    ev.push(Event::Out(Output::Error(why.into())));
                }
                ev.push(Event::Out(Output::CallsEnd));
                ev.push(Event::Out(Output::TurnComplete));
                ev.extend(self.go_on().map(Event::Reply));
            }
            _ => {}
        }
    }
}

impl Protocol for Live {
    fn name(&self) -> &'static str {
        "live"
    }

    fn request(&self) -> Result<Request> {
        let url = match self.endpoint.split_once("://") {
            Some(("http", rest)) => format!("ws://{rest}"),
            Some(("https", rest)) => format!("wss://{rest}"),
            Some(_) => self.endpoint.clone(),
            None => format!("wss://{}", self.endpoint),
        };
        let mut req = url.into_client_request().context("the live server's address isn't valid")?;
        req.headers_mut().insert("Authorization", HeaderValue::from_str(&format!("Bearer {}", self.key))?);
        Ok(req)
    }

    fn setup(&mut self) -> Vec<String> {
        // A new session waits for no call of the old one.
        (self.responding, self.owes_turn) = (false, false);
        self.pending.clear();
        let mut session = self.session.clone();
        if !self.talk.is_empty() {
            let said: Vec<&str> = self.talk.iter().map(String::as_str).collect();
            let text = format!("The line was renewed. This was said before, for you to know; don't answer it:\n{}", said.join("\n"));
            session["input"] = json!([{ "type": "message", "role": "developer", "content": [{ "type": "input_text", "text": text }] }]);
        }
        vec![json!({ "type": "session.start", "session": session }).to_string()]
    }

    fn input_rate(&self) -> u32 {
        RATE
    }

    fn max_fps(&self) -> f32 {
        1.0
    }

    fn audio(&mut self, pcm: &[i16]) -> String {
        json!({ "type": "session.input_audio.append", "audio": super::pcm16_to_base64(pcm) }).to_string()
    }

    fn screen_before_words(&self) -> bool {
        true
    }

    fn encode(&mut self, input: Input) -> Vec<String> {
        let mut out = Vec::new();
        match input {
            Input::Frame(jpeg) => {
                let image = format!("data:image/jpeg;base64,{}", b64(&jpeg));
                out.push(json!({ "type": "session.input_image.append", "image": image }).to_string());
                self.screen = Some(image);
            }
            Input::Text(t) => {
                self.remember("User", &t);
                let item = json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": t }] });
                out.push(json!({ "type": "response.item.create", "item": item }).to_string());
                self.owes_turn = true;
                out.extend(self.go_on());
            }
            Input::ToolResult { call_id, name, output } => {
                let mut parts = vec![json!({ "type": "input_text", "text": output })];
                parts.extend(self.screen.take().map(|url| json!({ "type": "input_image", "image_url": url })));
                let item = json!({ "type": "function_call_output", "call_id": call_id, "output": parts });
                out.push(json!({ "type": "response.item.create", "item": item }).to_string());
                self.pending.remove(&call_id);
                self.owes_turn |= !super::SILENT_TOOLS.contains(&name.as_str());
                out.extend(self.go_on());
            }
            Input::Audio(..) | Input::Note(_) | Input::Close => {}
        }
        out
    }

    fn decode(&mut self, text: &str) -> Vec<Event> {
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            log::warn!("live: unparseable server event");
            return Vec::new();
        };
        let delta = v["delta"].as_str().unwrap_or("");
        let mut ev = Vec::new();
        match v["type"].as_str().unwrap_or("") {
            "session.started" => ev.push(Event::Ready),
            "platform.queued" => ev.push(Event::Queued),
            "session.output_audio.delta" => {
                let pcm = base64_to_pcm16(delta).filter(|pcm| self.hush.admits(pcm));
                ev.extend(pcm.map(|pcm| Event::Out(Output::Audio(pcm, RATE))));
            }
            "session.playback.clear" => {
                self.model_done(&mut ev);
                ev.push(Event::Out(Output::Interrupted));
            }
            "session.input_transcript.delta" if !delta.is_empty() => {
                self.user.add(delta);
                ev.push(Event::Out(Output::UserTranscript { text: delta.into(), done: false }));
            }
            "session.output_transcript.delta" if !delta.is_empty() => {
                self.user_done(&mut ev);
                self.model.add(delta);
                ev.push(Event::Out(Output::ModelTranscript { text: delta.into(), done: false }));
            }
            "response.event" => self.response(&v["event"], &mut ev),
            "error" => {
                let e = &v["error"];
                if e["code"] == "server_error" {
                    log::warn!("live: {}", e["message"].as_str().unwrap_or("the server lost an answer"));
                    ev.push(Event::Out(Output::AnswerLost));
                    return ev;
                }
                let (code, msg) = (e["code"].as_str().unwrap_or(""), e["message"].as_str().unwrap_or("unknown error"));
                ev.push(Event::Out(Output::Error(if code.is_empty() { msg.into() } else { format!("{msg} ({code})") })));
            }
            _ => {}
        }
        ev
    }

    fn idle(&mut self) -> Vec<Event> {
        let mut ev = Vec::new();
        if self.user.paused(USER_PAUSE) {
            self.user_done(&mut ev);
        }
        if self.model.paused(MODEL_PAUSE) {
            self.model_done(&mut ev);
        }
        ev
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live(cfg: RealtimeConfig) -> Live {
        let tool = ToolSpec { name: "click", description: "Click.", parameters: json!({"type": "object"}) };
        Live::new(&cfg, "k".into(), "Be brief.", &[tool])
    }
    fn at(endpoint: &str) -> Live {
        live(RealtimeConfig { endpoint: Some(endpoint.into()), ..Default::default() })
    }
    fn types(msgs: &[String]) -> Vec<String> {
        msgs.iter().map(|m| serde_json::from_str::<Value>(m).unwrap()["type"].as_str().unwrap().into()).collect()
    }
    fn call(l: &mut Live, id: &str) -> Vec<Event> {
        l.decode(r#"{"type":"response.event","event":{"type":"response.created"}}"#);
        l.decode(&json!({"type": "response.event", "event": {"type": "response.output_item.done", "item":
            {"type": "function_call", "call_id": id, "name": "click", "arguments": "{\"x\":5}"}}}).to_string())
    }
    const COMPLETED: &str = r#"{"type":"response.event","event":{"type":"response.completed","response":{}}}"#;

    #[test]
    fn the_opening_carries_tools_and_only_what_was_set() {
        let mut l = live(RealtimeConfig { model: Some("m".into()), language: Some("ja-JP".into()), ..Default::default() });
        let v: Value = serde_json::from_str(&l.setup()[0]).unwrap();
        let s = &v["session"];
        assert_eq!((v["type"].as_str(), s["model"].as_str()), (Some("session.start"), Some("m")));
        assert_eq!(s["delegation"]["responses"]["model"], "m");
        assert_eq!(s["delegation"]["responses"]["tools"][0]["name"], "click");
        assert!(s["audio"].get("output").is_none(), "no voice was chosen, so the server uses its own");
        assert!(s["instructions"].as_str().unwrap().contains("ja-JP"));
        assert_ne!(s["instructions"], s["delegation"]["responses"]["instructions"], "speaking and working are told apart");
    }

    #[test]
    fn the_voice_is_briefed_in_the_language_of_the_call() {
        let han = |s: &str| s.chars().filter(|c| ('\u{4e00}'..='\u{9fff}').contains(c)).count() * 2 > s.chars().count();
        for l in ["zh-TW", "zh-CN", "ZH"] {
            assert!(han(&voice_brief(Some(l))) && voice_brief(Some(l)).contains(l), "{l}");
        }
        for l in [Some("en-US"), Some("fr-FR"), None] {
            assert!(!han(&voice_brief(l)), "{l:?}");
        }
    }

    #[test]
    fn a_lost_answer_is_not_the_end_of_the_call() {
        let mut l = live(RealtimeConfig::default());
        let e = l.decode(r#"{"type":"error","error":{"code":"server_error","message":"The model did not finish its answer."}}"#);
        assert_eq!(e, vec![Event::Out(Output::AnswerLost)]);
        let e = l.decode(r#"{"type":"error","error":{"code":"invalid_value","message":"No such voice."}}"#);
        assert_eq!(e, vec![Event::Out(Output::Error("No such voice. (invalid_value)".into()))]);
    }

    #[test]
    fn a_renewed_session_knows_what_was_said() {
        let mut l = live(RealtimeConfig::default());
        let first: Value = serde_json::from_str(&l.setup()[0]).unwrap();
        assert_eq!(first["session"]["input"], json!([]));
        l.encode(Input::Text("Find me a flight".into()));
        l.decode(r#"{"type":"session.output_transcript.delta","delta":"Which day?"}"#);
        l.decode(r#"{"type":"session.playback.clear"}"#);
        let next: Value = serde_json::from_str(&l.setup()[0]).unwrap();
        let text = next["session"]["input"][0]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("User: Find me a flight\nYou: Which day?"), "{text}");
    }

    #[test]
    fn streamed_silence_is_not_the_model_speaking() {
        let mut h = Hush::default();
        let (silence, faint, voice) = (vec![0; 960], vec![9; 960], vec![2_000; 960]);
        assert!(!h.admits(&silence) && !h.admits(&faint), "nothing was said yet");
        assert!(h.admits(&voice));
        let kept = (0..100).take_while(|_| h.admits(&silence)).count() * 960;
        assert!((RATE as usize / 10..=RATE as usize / 5).contains(&kept), "a pause between words stays: {kept}");
        assert!(!h.admits(&silence));
        assert!(h.admits(&voice), "and it speaks again");
    }

    #[test]
    fn addresses_are_taken_as_people_write_them() {
        for (typed, scheme) in [("a.example/v1", "wss"), ("https://a.example/v1", "wss"), ("http://127.0.0.1:9/v1", "ws"), ("ws://a.example", "ws")] {
            let r = at(typed).request().unwrap();
            assert_eq!(r.uri().scheme_str(), Some(scheme), "{typed}");
            assert_eq!(r.headers()["Authorization"], "Bearer k");
        }
        assert!(at("").request().is_err());
    }

    #[test]
    fn the_model_goes_on_after_its_turn_and_every_result() {
        let mut l = at("a");
        let ev = call(&mut l, "1");
        assert_eq!(ev, vec![Event::Out(Output::ToolCall(ToolCall { id: "1".into(), name: "click".into(), args: json!({"x": 5}) }))]);
        call(&mut l, "2");
        let result = |id: &str, name: &str| Input::ToolResult { call_id: id.into(), name: name.into(), output: "ok".into() };
        assert_eq!(types(&l.encode(result("1", "click"))), ["response.item.create"]);
        assert!(!l.decode(COMPLETED).iter().any(|e| matches!(e, Event::Reply(_))), "call 2 is still open");
        assert_eq!(types(&l.encode(result("2", "click"))), ["response.item.create", "response.create"]);
        // The result can also come before the turn is over.
        call(&mut l, "3");
        l.encode(result("3", "click"));
        assert!(l.decode(COMPLETED).iter().any(|e| matches!(e, Event::Reply(_))));
        // Nothing is asked after the task was finished.
        call(&mut l, "4");
        l.encode(result("4", "done"));
        assert!(!l.decode(COMPLETED).iter().any(|e| matches!(e, Event::Reply(_))));
    }

    #[test]
    fn an_utterance_ends_when_the_other_side_goes_on_or_it_pauses() {
        let mut l = at("a");
        l.decode(r#"{"type":"session.input_transcript.delta","delta":"Open "}"#);
        l.decode(r#"{"type":"session.input_transcript.delta","delta":"mail"}"#);
        assert!(l.idle().is_empty(), "more may follow at once");
        let whole = Event::Out(Output::UserTranscript { text: "Open mail".into(), done: true });
        assert_eq!(call(&mut l, "1")[0], whole);
        assert!(l.idle().is_empty(), "told once");
        l.decode(r#"{"type":"session.input_transcript.delta","delta":"Open mail"}"#);
        std::thread::sleep(USER_PAUSE);
        assert_eq!(l.idle(), vec![whole]);
        l.decode(r#"{"type":"session.output_transcript.delta","delta":"Sure"}"#);
        let ev = l.decode(r#"{"type":"session.playback.clear"}"#);
        assert_eq!(ev, vec![Event::Out(Output::ModelTranscript { text: "Sure".into(), done: true }), Event::Out(Output::Interrupted)]);
    }

    #[test]
    fn a_result_shows_the_screen_when_it_changed() {
        let mut l = at("a");
        let parts = |l: &mut Live| {
            let m = l.encode(Input::ToolResult { call_id: "1".into(), name: "click".into(), output: "ok".into() });
            let v: Value = serde_json::from_str(&m[0]).unwrap();
            v["item"]["output"].as_array().unwrap().iter().map(|p| p["type"].as_str().unwrap().to_string()).collect::<Vec<_>>()
        };
        l.encode(Input::Frame(vec![1]));
        assert_eq!(parts(&mut l), ["input_text", "input_image"]);
        assert_eq!(parts(&mut l), ["input_text"], "it has seen this one");
        l.encode(Input::Frame(vec![2]));
        assert_eq!(parts(&mut l), ["input_text", "input_image"]);
    }

    #[test]
    fn frames_sound_and_waiting_in_line() {
        let mut l = at("a");
        assert_eq!(types(&l.encode(Input::Frame(vec![1]))), ["session.input_image.append"]);
        assert_eq!(l.decode(r#"{"type":"platform.queued","position":2}"#), vec![Event::Queued]);
        assert_eq!(l.decode(r#"{"type":"session.output_audio.delta","delta":"6AMY/A=="}"#), vec![Event::Out(Output::Audio(vec![1000, -1000], RATE))]);
    }
}

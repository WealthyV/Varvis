//! Instant spoken (or typed) control while Varvis is working: "stop",
//! "wait", "go ahead", "yes, send it". These are recognised on the device and
//! acted on immediately, without a round trip to the model, so they feel as
//! natural as talking to a person. Anything longer ("stop the timer",
//! "wait, use the other file") is not a command and goes to the model as
//! new direction.

use crate::agent::AgentCmd;
use crate::shared::{FeedKind, Shared, Status};
use crossbeam_channel::Sender;
use std::sync::atomic::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    Stop,
    Pause,
    Resume,
    Yes,
    No,
}

const STOP: &[&str] = &[
    "stop", "stop it", "stop that", "stop now", "cancel", "cancel that", "cancel it",
    "never mind", "nevermind", "forget it", "abort", "quit", "quit it", "enough", "that's enough",
    "thats enough", "halt", "stop working", "stop everything", "kill it", "shut it down",
    "停", "停下", "停下來", "停止", "停掉", "取消", "別做了", "不要做了", "不用做了", "算了", "不用了", "夠了", "停下来", "别做了", "够了",
];
const PAUSE: &[&str] = &[
    "wait", "pause", "hold on", "hold up", "hang on", "one sec", "one second", "one moment",
    "just a sec", "just a second", "wait a sec", "wait a second", "wait a minute", "wait a moment",
    "hold on a sec", "hold on a second", "hang on a sec", "hang on a second", "hold it",
    "give me a sec", "give me a second", "freeze",
    "等", "等等", "等一下", "等一等", "等下", "先等等", "先等一下", "稍等", "稍等一下", "等我一下", "暫停", "先停一下", "慢著", "且慢", "暂停",
];
const RESUME: &[&str] = &[
    "continue", "go on", "go ahead", "keep going", "carry on", "resume", "proceed", "go",
    "you can continue", "keep at it", "back to it", "all good",
    "繼續", "接著做", "繼續做", "往下做", "可以繼續", "可以繼續了", "继续", "继续做", "接着做",
];
const YES: &[&str] = &[
    "yes", "yeah", "yep", "yup", "sure", "do it", "send it", "send", "confirm", "go ahead",
    "yes send it", "yes do it", "approve", "looks good", "that's fine", "thats fine", "correct",
    "好", "好的", "好啊", "可以", "可以的", "對", "對的", "是", "是的", "沒問題", "同意", "確認", "確定", "送出", "送吧", "傳吧", "傳送", "做吧", "行", "对", "没问题", "确认", "确定",
];
const NO: &[&str] = &[
    "no", "nope", "don't", "dont", "don't send", "dont send", "don't do it", "dont do it",
    "no don't", "no dont", "not yet", "cancel", "stop", "no stop",
    "不", "不要", "不行", "不可以", "先不要", "不要送", "不要傳", "不要傳送", "別送", "別傳", "還不要", "還沒", "取消", "停", "不用", "不同意", "别", "还没",
];

/// Words people put around a command that don't change it.
const FILLER: &[&str] = &[
    "ok", "okay", "hey", "um", "uh", "oh", "so", "please", "now", "right", "varvis",
    "open", "actually", "just", "alright", "hmm", "and", "thanks",
    "嗯", "呃", "那", "那個", "好", "好的", "欸", "請", "麻煩", "喂",
];

/// Lowercase, strip punctuation, collapse repeats ("stop stop" → "stop"),
/// and drop filler words at either end.
pub fn normalize(text: &str) -> String {
    let cleaned: String = text
        .to_lowercase()
        .replace('\u{2019}', "'")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '\'' || c == ' ' { c } else { ' ' })
        .collect();
    let mut words: Vec<&str> = Vec::new();
    for w in cleaned.split_whitespace() {
        if words.last() != Some(&w) {
            words.push(w);
        }
    }
    let known = |w: &[&str]| {
        let s = w.join(" ");
        [STOP, PAUSE, RESUME, YES, NO].iter().any(|l| l.contains(&s.as_str()))
    };
    // "停吧", "好喔": the particle at the end changes nothing.
    if let Some(last) = words.last_mut()
        && !known(&[*last])
        && let Some(bare) = last.strip_suffix(['吧', '啊', '喔', '哦', '啦', '呀', '囉'])
        && known(&[bare])
    {
        *last = bare;
    }
    while words.len() > 1 && FILLER.contains(&words[0]) && !known(&words) {
        words.remove(0);
    }
    while words.len() > 1 && FILLER.contains(&words[words.len() - 1]) && !known(&words) {
        words.pop();
    }
    words.join(" ")
}

/// Verbs that ask Varvis to do something on the computer.
const ACTION_VERBS: &[&str] = &[
    "open", "launch", "start", "go", "navigate", "visit", "click", "tap", "press", "hit",
    "type", "enter", "search", "google", "find", "look", "browse", "play", "close", "quit",
    "scroll", "select", "copy", "paste", "send", "email", "message", "text", "reply", "book",
    "buy", "order", "download", "upload", "install", "sign", "log", "fill", "submit", "show",
    "switch", "move", "drag", "save", "delete", "remove", "create", "add", "set", "turn",
    "check", "read", "post", "share", "connect", "follow", "like", "comment", "apply", "schedule",
    "call", "join", "mute", "unmute", "minimize", "maximize", "zoom", "refresh", "reload",
    "bookmark", "pin", "rename", "edit", "change", "update", "upgrade", "fix", "run", "watch",
];

/// Words in front of the verb that don't change the request.
const LEAD_IN: &[&str] = &[
    "can", "could", "would", "will", "you", "please", "hey", "ok", "okay", "so", "and", "then",
    "now", "also", "just", "i", "want", "need", "to", "let's", "lets", "go", "ahead", "after",
    "that", "next", "first", "varvis", "um", "uh", "right", "alright", "quickly",
];

/// References to what is on screen.
const SCREEN_WORDS: &[&str] = &[
    "screen", "looking at", "this page", "this tab", "this window", "this site", "this app",
    "this email", "this file", "this document", "on here", "in chrome", "in safari",
    "browser", "my desktop", "this video", "this one",
];

/// The same for Chinese, which has no spaces to split words at: what comes
/// before the verb, the verbs, and words for what is on screen.
const LEAD_IN_ZH: &[&str] = &[
    "請", "请", "麻煩", "麻烦", "幫我", "帮我", "幫忙", "你", "可以", "能不能", "可不可以", "我想要", "我想", "我要", "給我", "给我",
    "然後", "然后", "接著", "接着", "再", "先", "現在", "现在", "把",
];
const ACTION_VERBS_ZH: &[&str] = &[
    "打開", "打开", "開啟", "开启", "開", "开", "啟動", "启动", "關", "关", "點", "点", "按", "輸入", "输入", "搜尋", "搜索", "查", "找",
    "播放", "放", "捲", "滑", "往下", "往上", "選", "选", "複製", "复制", "貼上", "粘贴", "寄", "傳", "发", "發", "回覆", "回复", "訂", "订",
    "買", "买", "下載", "下载", "上傳", "上传", "安裝", "安装", "登入", "登录", "填", "切換", "切换", "移動", "移动", "拖", "儲存", "保存",
    "刪", "删", "新增", "建立", "加入", "設定", "设置", "截圖", "截图", "操作",
];
const SCREEN_WORDS_ZH: &[&str] = &[
    "螢幕", "屏幕", "畫面", "画面", "桌面", "這一頁", "這頁", "这一页", "這個網頁", "这个网页", "這個視窗", "这个窗口", "這個檔案", "这个文件",
    "這封信", "这封信", "這個 app", "這個app", "瀏覽器", "浏览器",
];

/// Whether a request needs the computer (screen, mouse, keyboard) rather
/// than a text answer. Used to route speech and chat to the right mode.
pub fn wants_computer(text: &str) -> bool {
    // Not `normalize`: that drops "open" as filler around commands.
    let n: String = text
        .to_lowercase()
        .replace('\u{2019}', "'")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '\'' || c == '.' { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if SCREEN_WORDS.iter().chain(SCREEN_WORDS_ZH).any(|w| n.contains(w)) {
        return true;
    }
    let mut zh = n.as_str();
    while let Some(rest) = LEAD_IN_ZH.iter().find_map(|w| zh.strip_prefix(w)) {
        zh = rest.trim_start();
    }
    if ACTION_VERBS_ZH.iter().any(|v| zh.starts_with(v)) {
        return true;
    }
    let words: Vec<&str> = n.split_whitespace().collect();
    // "go to linkedin": "go" is both a lead-in and a verb.
    if words
        .windows(2)
        .any(|w| w[0] == "go" && matches!(w[1], "to" | "back" | "into" | "onto"))
    {
        return true;
    }
    let verb = words.iter().find(|w| !LEAD_IN.contains(w));
    verb.is_some_and(|v| ACTION_VERBS.contains(v))
}

/// What a short utterance means, given what Varvis is doing.
/// `reviewing`: a sensitive action is waiting for approval.
pub fn classify(text: &str, reviewing: bool, paused: bool) -> Option<Intent> {
    let t = normalize(text);
    if t.is_empty() || t.split_whitespace().count() > 5 {
        return None;
    }
    let is = |list: &[&str]| list.contains(&t.as_str());
    if reviewing {
        if is(NO) {
            return Some(Intent::No);
        }
        if is(YES) {
            return Some(Intent::Yes);
        }
    }
    if is(STOP) {
        return Some(Intent::Stop);
    }
    if is(PAUSE) {
        return Some(Intent::Pause);
    }
    if paused && (is(RESUME) || is(YES)) {
        return Some(Intent::Resume);
    }
    None
}

/// Act on `text` if it is a control command for the current task or reply.
/// Returns true when it was handled (and must not be sent to the model).
pub fn handle(shared: &Shared, agent: &Sender<AgentCmd>, text: &str) -> bool {
    let running = shared.running.load(Ordering::SeqCst);
    let chatting = shared.chatting.load(Ordering::SeqCst);
    if !running && !chatting {
        return false;
    }
    let status = shared.status();
    let reviewing = matches!(status, Status::Review(_));
    let paused = matches!(status, Status::Paused);
    let Some(intent) = classify(text, reviewing, paused) else { return false };
    log::info!("command {intent:?} from {text:?}");
    crate::speech::stop();
    match intent {
        Intent::Stop => {
            shared.request_stop();
            let _ = agent.send(AgentCmd::Stop);
        }
        Intent::Pause if running => {
            shared.voice_paused.store(true, Ordering::SeqCst);
            shared.takeover.store(true, Ordering::SeqCst);
            shared.set_status(Status::Paused);
        }
        Intent::Pause => {
            // A chat reply can't be paused; stop it instead.
            shared.request_stop();
            let _ = agent.send(AgentCmd::Stop);
        }
        Intent::Resume => {
            let _ = agent.send(AgentCmd::Resume);
        }
        Intent::Yes => {
            let _ = agent.send(AgentCmd::ApproveReview);
        }
        Intent::No => {
            let _ = agent.send(AgentCmd::CancelReview);
        }
    }
    shared.push_feed(FeedKind::User, text.trim().to_string());
    shared.repaint();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_stops() {
        for s in ["Stop.", "stop stop stop", "Okay, stop!", "Never mind.", "hey stop please", "Cancel that.", "Stop it now"] {
            assert_eq!(classify(s, false, false), Some(Intent::Stop), "{s}");
        }
    }

    #[test]
    fn pauses_and_resumes() {
        assert_eq!(classify("Wait, wait.", false, false), Some(Intent::Pause));
        assert_eq!(classify("Hold on a sec", false, false), Some(Intent::Pause));
        assert_eq!(classify("hang on", false, false), Some(Intent::Pause));
        assert_eq!(classify("Okay, go ahead.", false, true), Some(Intent::Resume));
        assert_eq!(classify("go ahead", false, false), None); // not paused: not a command
        assert_eq!(classify("All good", false, true), Some(Intent::Resume));
    }

    #[test]
    fn reviews() {
        assert_eq!(classify("Yes, send it.", true, false), Some(Intent::Yes));
        assert_eq!(classify("No, don\u{2019}t.", true, false), Some(Intent::No));
        assert_eq!(classify("stop", true, false), Some(Intent::No));
        assert_eq!(classify("yes", false, false), None);
    }

    #[test]
    fn real_requests_are_not_commands() {
        for s in [
            "stop the timer",
            "wait for the page to load then click login",
            "cancel my 3pm meeting",
            "open safari",
            "Varvis",
        ] {
            assert_eq!(classify(s, false, false), None, "{s}");
        }
    }

    #[test]
    fn routes_actions_to_computer() {
        assert!(wants_computer("Open Chrome"));
        assert!(wants_computer("and then open LinkedIn"));
        assert!(wants_computer("can you go to linkedin.com"));
        assert!(wants_computer("What am I looking at?"));
        assert!(wants_computer("please search for flights to Tokyo"));
        assert!(!wants_computer("what's the capital of France"));
        assert!(!wants_computer("tell me a joke"));
        assert!(!wants_computer("how are you doing today"));
    }

    #[test]
    fn chinese_commands() {
        for (s, reviewing, paused, want) in [
            ("停！", false, false, Some(Intent::Stop)),
            ("停停停", false, false, None),
            ("停，停，停", false, false, Some(Intent::Stop)),
            ("算了", false, false, Some(Intent::Stop)),
            ("等一下。", false, false, Some(Intent::Pause)),
            ("好，繼續吧", false, true, Some(Intent::Resume)),
            ("繼續", false, false, None),
            ("好喔", true, false, Some(Intent::Yes)),
            ("可以", true, false, Some(Intent::Yes)),
            ("不要", true, false, Some(Intent::No)),
            ("好，不要送", true, false, Some(Intent::No)),
            ("好", false, false, None),
            ("等網頁開好再按登入", false, false, None),
            ("取消明天三點的會議", false, false, None),
            ("不好", true, false, None),
        ] {
            assert_eq!(classify(s, reviewing, paused), want, "{s}");
        }
        for s in ["幫我打開 Safari", "請你查一下明天的天氣", "我的畫面上是什麼？", "把這封信刪掉"] {
            assert!(wants_computer(s), "{s}");
        }
        for s in ["法國的首都是哪裡", "講個笑話", "你好嗎"] {
            assert!(!wants_computer(s), "{s}");
        }
    }
}

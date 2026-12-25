<div align="center">

<img src="assets/icon-256.png" alt="Varvis" width="112">

# Varvis

**Talk to your computer, and it does the work.**<br>
A computer-use agent for macOS, written in Rust. It sees your screen, clicks, types and talks with you while it works.

[![CI](https://github.com/WealthyV/Varvis/actions/workflows/ci.yml/badge.svg)](https://github.com/WealthyV/Varvis/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![Platform: macOS](https://img.shields.io/badge/platform-macOS%2012.3%2B-lightgrey.svg)](#install)

[繁體中文](README.zh-TW.md) · [Install](#install) · [Two types](#two-types) · [Phone](docs/phone.md) · [Guide](docs/guide.md)

</div>

> Early software. It moves your mouse and types on your keyboard: watch what it does, especially at first.

## What it does

- **Say it or type it.** "Find the cheapest return flight from Taipei to Tokyo", and it opens the browser, fills in the form and tells you the price.
- **Talk while it works.** In full duplex the microphone stays on. Ask something else, change your mind, or say "stop" at any moment.
- **A list of moves at a time.** It plans click, type, enter, click in one go and does them without asking the model in between.
- **More than one display.** It works on the display its window is on, while you use the other.
- **Asks before it matters.** Sending, posting, paying and deleting wait for your OK. Say yes, or press the button.
- **From your phone.** Your screen and a call with it in the phone's browser, over [Tailscale](https://tailscale.com). See [docs/phone.md](docs/phone.md).

## Two types

Choose one in **Settings → Live**.

| | Full duplex | Turn by turn |
|---|---|---|
| Services | WealthyV, or any server that speaks the GPT Live protocol | Gemini Live, OpenAI Realtime |
| Microphone | On until you turn it off; it hears you while it talks and works | You say something, it answers and acts, then it's your turn |
| Typed tasks | Go to the same model | Go to the chat model you set up |

Without a live service, typed tasks work with any chat model: Ollama, OpenAI, Anthropic, OpenRouter and others. See [Choose a model](docs/guide.md#choose-a-model).

## Install

You need macOS 12.3 or later and [Rust](https://rustup.rs). There is no ready-made download yet.

```sh
git clone https://github.com/WealthyV/Varvis.git
cd Varvis
scripts/make-signing-cert.sh    # once: a local signature, so macOS remembers the permissions
scripts/bundle-macos.sh
cp -R target/Varvis.app /Applications/
```

Open Varvis and allow **Screen Recording**, **Accessibility** and **Microphone** when macOS asks, then quit and open it again. Pick a service in **Settings → Live**.

To look around first, without a model or a key: `cargo run --release -- --demo`

Linux (Hyprland) and Windows come from Open Skydive and are experimental: [docs/linux.md](docs/linux.md), [docs/windows.md](docs/windows.md). Full duplex was only tried on macOS.

## Privacy

- With a hosted service your voice and pictures of your screen go to that service. In full duplex the microphone stays on until you turn it off, and the screen is sent while you talk or it works.
- With a local model everything stays on your computer.
- Kept on your Mac: settings, text transcripts, and logs of the terminal commands it ran and how long its steps took. Your voice and the pictures of your screen are not written to disk.
- What it checks before risky steps is a safety net, not a guarantee. It judges a button partly by its words, in English, Chinese and Japanese.

## Languages

The app is in English and Traditional Chinese and follows the system. A new language is one table: [`src/i18n/zh_hant.rs`](src/i18n/zh_hant.rs).

## More

- [Guide](docs/guide.md): every option, how it works inside, benchmarks
- [Live calls](docs/live-calls.md), [everything else it does](docs/features.md), [MCP server](docs/mcp-server.md)
- [Security](SECURITY.md): please report problems privately

## Thanks

Varvis is built on **[Open Skydive](https://github.com/Rikinshah787/open-skydive)** by Rikin Shah and its contributors. Most of what is here is their work. Varvis adds the full-duplex calls, the list of moves, several displays, Chinese, and the changes that go with them.

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. The name and the icon are not included: see [NOTICE.md](NOTICE.md).

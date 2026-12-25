<div align="center">

<img src="assets/icon-256.png" alt="Varvis" width="112">

# Varvis

**用講的，電腦就幫你做。**<br>
macOS 上的電腦操作助理，用 Rust 寫成。它看得到你的畫面，會點按、打字，邊做邊跟你對話。

[English](README.md) · [安裝](#安裝) · [兩種類型](#兩種類型) · [手機](docs/phone.md) · [完整說明（英文）](docs/guide.md)

</div>

> 這還是早期版本。它會移動你的滑鼠、替你打字，剛開始用時請看著它做。

## 可以做什麼

- **用說的或打字都行。** 說「查台北到東京最便宜的來回機票」，它就打開瀏覽器、填好表單，再告訴你價格。
- **邊做邊聊。** 全雙工模式下麥克風一直開著，隨時可以插問別的事、改變主意，或叫它停。
- **一次做一串動作。** 點按、打字、按 Enter 一次排好，中間不用每步都問模型。
- **支援多個螢幕。** 它在視窗所在的那台螢幕上做事，你可以同時用另一台。
- **重要的事先問你。** 傳送、發布、付款、刪除都會等你同意，用說的或按按鈕都可以。
- **手機也能用。** 透過 [Tailscale](https://tailscale.com)，在手機瀏覽器看畫面、跟它通話，見 [docs/phone.md](docs/phone.md)。

## 兩種類型

在 **設定 → 即時通話** 選擇。

| | 全雙工 | 一問一答 |
|---|---|---|
| 服務 | WealthyV，或任何支援 GPT Live 協定的伺服器 | Gemini Live、OpenAI Realtime |
| 麥克風 | 一直開著，直到你關掉；它說話和做事時也聽得到你 | 你說一句，它回答並動手，再換你說 |
| 打字交代 | 交給同一個模型 | 交給你設定的聊天模型 |

沒有即時服務也能用打字交代，支援 Ollama、OpenAI、Anthropic、OpenRouter 等模型。

## 安裝

需要 macOS 12.3 以上和 [Rust](https://rustup.rs)。目前還沒有可以直接下載的安裝檔。

```sh
git clone https://github.com/WealthyV/Varvis.git
cd Varvis
scripts/make-signing-cert.sh    # 只要做一次：建立本機簽章，macOS 才會記住權限
scripts/bundle-macos.sh
cp -R target/Varvis.app /Applications/
```

打開 Varvis，依 macOS 的提示允許**螢幕錄製**、**輔助使用**和**麥克風**，再結束並重新打開，然後到 **設定 → 即時通話** 選擇服務。

想先看看介面，不需要模型或金鑰：`cargo run --release -- --demo`

Linux（Hyprland）和 Windows 的支援來自 Open Skydive，仍是實驗階段。全雙工只在 macOS 上試過。

## 隱私

- 使用線上服務時，你的聲音和螢幕畫面會傳到那個服務。全雙工的麥克風會一直開著，直到你關掉；畫面則是在你說話或它做事時傳送。
- 使用本機模型時，資料都留在你的電腦上。
- 存在你 Mac 上的有：設定、文字紀錄，以及它跑過哪些終端機指令、每一步花多久的紀錄。你的聲音和螢幕畫面不會寫進硬碟。
- 危險步驟前的確認是一道保險，不是保證。它有一部分是看按鈕上的字來判斷，支援中文、英文和日文。

## 致謝

Varvis 建立在 Rikin Shah 和貢獻者們的 **[Open Skydive](https://github.com/Rikinshah787/open-skydive)** 之上，這裡大部分的程式是他們的成果。Varvis 加上了全雙工通話、一次做一串動作、多螢幕、中文，以及相關的修改。

## 授權

[MIT](LICENSE-MIT) 或 [Apache-2.0](LICENSE-APACHE)，可自行選擇。名稱和圖標不包含在內，見 [NOTICE.md](NOTICE.md)。

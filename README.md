# hangar

用來管理多個 AI agent 的終端機。以 Rust 開發：框架是 [Weave](https://github.com/faberline/weave)
（`weave-desktop`，仍是實驗性質），元件庫是 [Surface](https://github.com/faberline/surface)。

## 模型

- **Workspace**：使用者自己命名的一組 session。hangar 不假設它是 project 或 repo。
- **Session**：一個分頁，等於一個工作資料夾加上在裡面執行的程式（`claude`、`codex` 或 shell）。
  分頁標題是資料夾名稱；資料夾是 git checkout 時會顯示 branch。

## 結構

- `src/lib.rs`：模型與狀態操作（不依賴 signal，可單獨測試）、`app()`（把狀態放進一個 Weave signal）、快捷鍵。
- `src/view.rs`：用 Surface 元件畫主視窗。view function 只讀狀態，控制項帶著修改 signal 的 `Action`。
- `src/live.rs`：活的終端機畫面，連接 `terminal::Terminal` 與 Surface：重畫、尺寸、鍵盤、IME、選取、剪貼簿、捲動。
- `src/cells.rs`：把畫面快照轉成 Surface 的 `CellGrid`（顏色、樣式、選取範圍）。
- `src/input.rs`：把按鍵與貼上的文字編碼成送進 PTY 的位元組。
- `src/look.rs`：所有顏色與終端機字型。要改外觀，改這個檔案。
- `src/main.rs`：建立視窗，把 host 的 wake handle 交給 app。

`Cargo.toml` 裡 Surface 的網址與 `rev` 必須和 Weave 用的完全相同，否則 Cargo 會建出兩份 Surface。

## 終端機層

`src/terminal/` 在 PTY 裡執行程式，把輸出解析成字元格快照。不依賴 UI 框架。

- VT 解析使用 `alacritty_terminal`。
- 預設 shell 是 rush。rush 目前沒有固定的安裝位置，所以要用 `HANGAR_SHELL` 指定它的路徑。
  `HANGAR_SHELL` 也可以指定其他 shell（路徑或 `PATH` 上的名稱）。
  沒有設定時只在 `PATH` 上找 `rush`，找不到就回報錯誤，不會改用 `$SHELL`。
  `PATH` 上的 `rush` 可能是舊版本，所以建議一律明確指定。
- 子行程的環境：`TERM=xterm-256color`、`COLORTERM=truecolor`、`TERM_PROGRAM=hangar`；
  沒有任何 locale 變數時設 `LC_CTYPE=UTF-8`。
- 程式查詢前景色與背景色（OSC 10、OSC 11）時，回覆畫面實際使用的顏色。

## 目前狀態

已有主視窗版面：workspace 側欄（篩選、狀態計數）、session 分頁、資訊列、快捷鍵列。

第一個 workspace 的第一個 session 是活的 shell，在家目錄啟動。啟動失敗時，分頁裡顯示錯誤訊息。
其他 session 是範例資料（`src/sample.rs`）。

終端機畫面：

- 16 色、256 色、truecolor、粗體、淡色、底線、反白、中日韓寬字元、游標。
  斜體和刪除線目前不會畫出來（Surface 的 `CellGrid` 還不支援）。
- 字型是 `/System/Library/Fonts/Menlo.ttc`，13 px，行高 15 px。
- 視窗大小改變時，PTY 的欄列數跟著改變。
- 用滑鼠滾輪看 scrollback；打字會回到最下方。
- 按鍵：Enter、Backspace、Delete、Tab、Escape、方向鍵（含 application cursor mode）、Home、End、
  Page Up、Page Down、Ctrl 組合鍵。F1–F12、Insert、Option 當 Meta 還沒有（Surface 尚未傳遞這些鍵）。
- 文字與輸入法的組字由游標位置的輸入框接收。
- 拖曳滑鼠選取，`⌘C` 複製、`⌘V` 貼上；程式開啟 bracketed paste 時會使用它。

尚未實作：新增或關閉 workspace 和 session、shell 結束時的提示、拖曳到邊緣時自動捲動、
alternate screen 裡的滾輪、游標閃爍、agent 狀態偵測、通知。

快捷鍵：`⌘J` 跳到下一個等待中的 session、`⌘1..9` 切換分頁、`⌘⇧[` 和 `⌘⇧]` 切換 workspace。

設計稿在 `design/main-window.html`。

## 執行

```sh
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR=/tmp/cargo-target/hangar-main
CARGO_BUILD_JOBS=2 cap cargo run
```

第一次建置要抓取 Weave 和 Surface。如果 Cargo 因為 GitHub 認證而抓不到，而這台機器用 SSH 連 GitHub，
可以只在當次指令改走 SSH：

```sh
CARGO_NET_GIT_FETCH_WITH_CLI=true GIT_CONFIG_COUNT=1 \
  GIT_CONFIG_KEY_0=url.git@github.com:faberline/.insteadOf \
  GIT_CONFIG_VALUE_0=https://github.com/faberline/ cargo fetch
```

## 截圖與自動操作

以 `devtools` feature 建置，並讓 `SURFACE_DEVTOOLS_SESSION` 指向一個還不存在的檔案。
app 會在 loopback 提供 Surface devtools protocol（`Page.screenshot`、`Action.activate`、`Action.fill`）。

```sh
SURFACE_DEVTOOLS_SESSION=/tmp/hangar.session CARGO_BUILD_JOBS=2 cap cargo run --features devtools
```

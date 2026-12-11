# hangar

用來管理多個 AI agent 的終端機。以 Rust 和 [Surface](https://github.com/faberline/surface) 開發。

## 模型

- **Workspace**：使用者自己命名的一組 session。hangar 不假設它是 project 或 repo。
- **Session**：一個分頁，等於一個工作資料夾加上在裡面執行的程式（`claude`、`codex` 或 shell）。
  分頁標題是資料夾名稱；資料夾是 git checkout 時會顯示 branch。

## 目前狀態

已有主視窗版面：workspace 側欄（篩選、狀態計數）、session 分頁、資訊列、快捷鍵列。
資料是範例資料（`src/sample.rs`）。

尚未實作：PTY 與終端機畫面、新增或關閉 workspace 和 session、agent 狀態偵測、通知。

快捷鍵：`⌘J` 跳到下一個等待中的 session、`⌘1..9` 切換分頁、`⌘⇧[` 和 `⌘⇧]` 切換 workspace。

設計稿在 `design/main-window.html`。

## 執行

```sh
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR=/tmp/cargo-target/hangar-main
CARGO_BUILD_JOBS=2 cap cargo run
```

## 截圖與自動操作

以 `devtools` feature 建置，並讓 `SURFACE_DEVTOOLS_SESSION` 指向一個還不存在的檔案。
app 會在 loopback 提供 Surface devtools protocol（`Page.screenshot`、`Action.activate`、`Action.fill`）。

```sh
SURFACE_DEVTOOLS_SESSION=/tmp/hangar.session CARGO_BUILD_JOBS=2 cap cargo run --features devtools
```

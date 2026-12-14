# hangar

用來管理多個 AI agent 的終端機。以 Rust 開發：框架是 [Weave](https://github.com/faberline/weave)
（`weave-desktop`，仍是實驗性質），元件庫是 [Surface](https://github.com/faberline/surface)。

## 模型

- **Workspace**：使用者自己命名的一組 session。hangar 不假設它是 project 或 repo。
- **Session**：一個分頁，等於一個工作資料夾加上在裡面執行的程式（`claude`、`codex`、`agy` 或 shell）。
  分頁標題是資料夾名稱；資料夾是 git checkout 時會顯示 branch。

## 結構

- `src/lib.rs`：模型與狀態操作（不依賴 signal，可單獨測試）、`app()`（範例資料）、`live_app()`（真的 shell）、快捷鍵。
- `src/strip.rs`：分頁列目前捲到哪裡、文字用 app 的字型量起來多寬。
- `src/view.rs`：畫主視窗（圖示是 Surface 的 Material Symbols）。view function 只讀狀態，控制項帶著修改 signal 的 `Action`。
- `src/live.rs`：活的終端機畫面，連接 `terminal::Terminal` 與 Surface：重畫、尺寸、鍵盤、IME、選取、剪貼簿、捲動。
- `src/store.rs`：重新啟動後要保留的內容，寫進檔案與讀回。
- `src/sessions.rs`：每個分頁背後的終端機：開啟、關閉、哪一個在畫面上。
- `src/dialog.rs`：「New workspace」對話框（Surface 的 basic dialog 與 outlined text field）。
- `src/new_workspace.rs`：對話框的內容，以及列出、檢查資料夾（在自己的 thread 上）。
- `src/wake.rs`：以單一共用背景計時器（`SharedWaker`）限制終端機喚醒視窗的頻率，避免每個分頁各自開啟睡眠執行緒。
- `src/git_head.rs`：不啟動子行程、直接讀取 `.git/HEAD`（含 worktree `gitdir:`）並以 `(dev, ino, mtime)` 快取偵測 git branch。
- `src/rush_bridge.rs`：自動監管 `rush --daemon`、建立 `shims/` 並注入多 agent 環境變數，以及透過 `rpc.sock`（與 Seatbelt POSIX FIFO 後備）輪詢遙測與控制並行閘門（gate）。
- `src/sys_metrics.rs`：不啟動子行程、直接呼叫 macOS Mach／IOKit（快取 `IOAccelerator` 與 `IOBlockStorageDriver` handle）／`statvfs`／`libproc` 每 2 秒取樣主機資源與各分頁程序樹（詳見 `docs/system-metrics.md`）。
- `src/telemetry_view.rs`：頂部列 `sys-capsule` 與 `rush` 膠囊，以及採用固定槽位虛擬化（fixed-slot virtualization）的主機資源、分頁程序樹與 Rush 遙測面板。
- `src/cells.rs`：把畫面快照轉成 Surface 的 `CellGrid`（顏色、樣式、選取範圍）。
- `src/input.rs`：把按鍵與貼上的文字編碼成送進 PTY 的位元組。
- `src/look.rs`：所有顏色與字型。要改配色或字型，改這個檔案。
- `src/main.rs`：建立視窗，把 host 的 wake handle 交給 app。

`Cargo.toml` 裡 Surface 的網址與 `rev` 必須和 Weave 用的完全相同，否則 Cargo 會建出兩份 Surface。

## 終端機層

`src/terminal/` 在 PTY 裡執行程式，把輸出解析成字元格快照。不依賴 UI 框架。

- VT 解析使用 `alacritty_terminal`。它會丟掉不認得的 OSC，所以 OSC 7501 由 `src/terminal/status.rs`
  讀同一份位元組（見下面的「Agent 狀態」）。
- shell 依序取用：
  1. `HANGAR_SHELL`（路徑或 `PATH` 上的名稱）。指到不是可執行檔的東西就是錯誤，不會改用別的。
  2. `~/.local/bin/rush`（rush 的安裝位置）。
  3. `PATH` 上的 `rush`。
  4. `$SHELL`，分頁裡會提示找不到 rush。
  四者都沒有時，分頁顯示錯誤。
- 子行程的環境：`TERM=xterm-256color`、`COLORTERM=truecolor`、`TERM_PROGRAM=hangar`；
  沒有任何 locale 變數時設 `LC_CTYPE=UTF-8`。
- 程式查詢前景色與背景色（OSC 10、OSC 11）時，回覆畫面實際使用的顏色。

## 目前狀態

已有主視窗版面：workspace 側欄（篩選、狀態計數）、session 分頁、資訊列、快捷鍵列。

啟動後有一個家目錄的 workspace 和一個 shell 分頁。`⌘T` 或分頁列的 `+` 開新分頁，
分頁上的 `×` 或 `⌘W` 關閉分頁並結束它的程式；關掉最後一個分頁時會開一個新的 shell。
背景分頁的程式繼續執行，但輸出不重畫畫面；只有回報的狀態改變時才重畫。

分頁標題是它的 shell 目前所在資料夾的名稱（家目錄是 `~`），資訊列顯示完整路徑。路徑是向系統問 shell 行程
得到的（`proc_pidinfo`），shell 不需要任何設定。只在有輸出時讀取，最多每 0.1 秒一次，名稱改變才重畫。
分頁上的名稱超過 28 欄（中文字算 2 欄）時截斷並加上「…」。
限制：`cd` 之後完全沒有輸出的話，要到下一次輸出才更新；在分頁裡另外啟動的子 shell，它的 `cd` 不會反映。
shell 結束時分頁會顯示結束代碼或 signal，按「Start again」在原分頁開新的 shell；
啟動失敗時，分頁裡顯示錯誤訊息。

`cargo run -- --sample` 改顯示範例資料（`src/sample.rs`），不啟動任何程式，用來和設計稿比較。

終端機畫面：

- 16 色、256 色、truecolor、粗體、淡色、底線、刪除線、反白、中日韓寬字元、游標。
  斜體目前不會畫出來（Surface 的 `CellGrid` 還不支援）。
- 16 個 ANSI 色是終端機自己的色盤（`src/look.rs`），和介面的 Material 色彩分開。一般的紅到青六色當文字時，
  與終端機背景的對比至少 4.5:1；當背景時，與預設文字的對比至少 3.2:1。
- 終端機和路徑用 JetBrains Mono 13 px，其他文字用 Roboto Flex；中文由 Surface 內建的 fallback 字型顯示。
  列高 17 px，是字型自己的行高。框線字元由 Surface 畫成圖形，在這個列高下相接。
- 終端機不做連字。Surface 沒有 font feature 的設定，所以載入時把記憶體中那份 JetBrains Mono 的
  `calt` 改名；字型檔本身沒有改。
- 標題用 Roboto Flex 500，其他文字用 400。Surface 的文字引擎（cosmic-text 0.12）不使用可變字型的
  weight 軸，所以兩個字重各用一個靜態字型檔（見下面的「字型」）。
- 視窗大小改變時，PTY 的欄列數跟著改變。
- 用滑鼠滾輪看 scrollback；打字會回到最下方。
- 按鍵：Enter、Backspace、Delete、Tab、Escape、方向鍵（含 application cursor mode）、Home、End、
  Page Up、Page Down、Insert、F1–F12、Ctrl 組合鍵。Option 留給鍵盤配置打字，不當 Meta。
- 文字與輸入法的組字由游標位置的輸入框接收；程式把游標隱藏起來時，仍放在游標所在的位置。
- 拖曳滑鼠選取，`⌘C` 複製、`⌘V` 貼上；程式開啟 bracketed paste 時會使用它。

尚未實作：關閉 workspace、拖曳到邊緣時自動捲動、
alternate screen 裡的滾輪、游標閃爍、通知。

## 重新啟動之後

workspace（名稱、資料夾、順序）、它們的分頁（順序與目前所在資料夾），以及選取的 workspace 與分頁，
關掉 hangar 再開仍在。執行中的程式、輸出、捲動紀錄、agent 狀態、篩選文字與視窗大小不保存。

每個分頁在原本的資料夾開一個新的 shell，到第一次顯示時才啟動；在那之前分頁只有資料夾名稱，狀態是 Idle。
資料夾不見了的分頁會顯示「shell 沒有啟動」的畫面，可以重試。

檔案是 `~/Library/Application Support/hangar/workspaces.json`，只有使用者能讀，內含版本號。
變更後不到一秒就在背景寫入：先寫同一資料夾的暫存檔、同步到磁碟，再改名覆蓋。`--sample` 與 `--smoke`
不讀也不寫它。

- 檔案損壞時開啟預設視窗，原檔改名為 `workspaces.json.damaged-<時間>` 保留。
- 較新版本的 hangar 寫的檔案、或讀不了的檔案：開啟預設視窗，不覆蓋，這次的變更不保存（訊息印在 stderr）。
- 寫入失敗（磁碟滿、沒有權限）不影響視窗，下一次變更再試。
- 同時開兩個 hangar 視窗時檔案不會損壞，但後寫入的那個蓋掉另一個的內容。

## 分頁列

分頁放不下時，分頁列可以用滑鼠滾輪或觸控板左右捲動，被切掉的一側淡出。用快捷鍵、點擊、開關分頁、
切換 workspace 或改變視窗大小之後，選取的分頁會完整捲進畫面；分頁狀態改變不會移動分頁列。
分頁列右邊的數字按鈕打開所有分頁的清單：點一列（或用 `↑` `↓` 與 `Enter`）切換，`Esc` 關閉。

分頁寬度用 app 的字型量出來。比整個分頁列還寬的分頁（分支名稱很長時）顯示它的結尾和關閉按鈕。

限制：Surface 不提供捲動位置與節點排好的寬度，所以 hangar 自己記捲動位置，並用 `surface-wgpu` 的
`TextSystem` 另外量一次文字。清單固定 240px 寬。

## 建立 workspace

側欄篩選欄旁的 `+` 開啟「New workspace」對話框。

- Folder 填完整路徑，`~` 是家目錄。下面列出符合的資料夾（不分大小寫，最多 50 個，清單可捲動），
  git checkout（包含 `.git` 是檔案的 worktree）標示 `git`。不列檔案；隱藏資料夾只在打了 `.` 時列出。點一列就採用它。
- Name 跟著資料夾名稱，改過之後就不再跟著；清空時用資料夾名稱。
- Create 或 Enter 只接受存在且打得開的資料夾，否則欄位顯示原因。Cancel 或 Esc 關閉。
- 新的 workspace 排在最後並被選取，開一個在該資料夾的 shell。之後的新分頁也從該資料夾開始；
  家目錄那個 workspace 照舊。
- 對話框開著時，視窗快捷鍵不作用。
- 列資料夾和檢查資料夾都在別的 thread，慢的磁碟不會卡住視窗。

限制：還不能用 `↑` `↓` 選取、用 `Tab` 補完（Surface 的文字欄位沒有提供按鍵處理）；關閉對話框後鍵盤回到終端機，
就算開啟前游標在篩選欄；Create 是文字按鈕，欄位是 Surface 的樣式，和設計稿不完全相同。
workspace 不能關閉、改名或排序，重開 hangar 後也不保留。

## Agent 狀態

分頁的狀態來自程式自己的回報：[Program Status Protocol](https://www.superlogical.com/rex/docs/build/program-status)
（OSC 7501，revision 0.4）。Claude Code v2.1.295 以後，終端機回覆它的查詢時就會回報。

| 回報 | 分頁狀態 |
|---|---|
| `blocked` | Waiting |
| `error` | Waiting（還沒有自己的設計，先讓 `⌘J` 找得到） |
| `done` | Done |
| `working` | Running |
| `idle`，或沒有回報 | Idle |

- 一個終端機有多筆紀錄時，最急的那一筆決定分頁：`blocked`、`error`、`done`、`working`、`idle`。
- 那一筆（或它的上層紀錄）的 `app` 是 `claude-code` 時分頁標示 `claude`，是 `codex`／`codex-cli`／`openai-codex` 時標示 `codex`，是 `agy`／`agy-cli`／`antigravity`／`antigravity-cli` 時標示 `agy`，其他情況標示 `shell`。
- `done` 和 `error` 在使用者對該終端機按鍵、輸入或貼上後變成 Idle；只切到那個分頁不會。
- `working`、`blocked`、`idle` 在 shell 提示符號（OSC 133 A）、程式結束時移除。zsh 預設不送 OSC 133，
  所以送出回報的 job 消失、或 shell 回到前景時也會移除。
- 回報是不可信的輸入：超過規格限制、base64 解不開或含控制字元的回報整筆丟棄；寫回 PTY 的只有查詢回覆。
  `title`、`msg`、`progress` 驗證後會顯示在資訊列。

## Rush 加速與遙測面板

當分頁使用 `rush` 作為 shell 時，hangar 會自動在 `/tmp/hangar-rush-<uid>`（權限 `0700`）啟動 `rush --daemon`、建立 `shims/`（`rush-agent`、`sh`、`bash`、`zsh`），並為每個分頁注入 `HANGAR_SESSION_ID`、`RUSH_DAEMON_DIR`、`CLAUDE_CODE_SHELL_PREFIX`、`RUSH_LOGIN_SHELL`、`SHELL`、`RUSH_SHIM_DIR` 與前置 `PATH`。

- 頂部列右側的 `sys-capsule`（`CPU · Mem`，GPU ≥ 20% 或可用磁碟 < 60 GB 時動態追加）與 `rush` 膠囊均可點擊或按 `⌘⇧M` 切換遙測面板（按 `Esc` 回到終端機）；主機資源採 2 秒週期與 deadband 節流，不觸發非必要重繪或磁碟寫入。
- 資訊列會顯示資料夾路徑、git branch、目前分頁執行中的子命令數量、程序樹資源（程序數／CPU%／記憶體），以及 OSC 7501 任務摘要／進度。
- 遙測面板的 Host Hardware（CPU／Apple GPU／Memory／Disk）、Session Swarm Resources（固定 6 列）、Top Command Forms（固定 10 列）與 Fallback Reasons（固定 5 列）皆採用固定節點槽位虛擬化，捲動或即時更新時不改變 MicroDOM 拓撲。

限制：判斷「哪個 job 送的」用的是讀到回報當下的前景 process group。送完回報立刻結束的程式可能被算成
shell 送的，它的紀錄要等下一個 OSC 133 A 或程式結束才移除。

## 快捷鍵

| 按鍵 | 動作 |
|---|---|
| `⌘T`、`⌘W` | 開新分頁、關閉分頁 |
| `⌘←` `⌘→`、`⌘⇧[` `⌘⇧]` | 目前 workspace 的上一個、下一個分頁（頭尾相接） |
| `⌘P` | 開啟／關閉跨 workspace 分頁搜尋面板（Go to tab；以 `↑` `↓` 選取、`Enter` 切換、`Esc` 或 `⌘P` 關閉） |
| `⌘1`–`⌘9` | 側欄順序的第 1 到第 9 個 workspace；篩選中也按全部 workspace 計算，沒有那個編號就不動作 |
| `⌘↑` `⌘↓` | 上一個、下一個 workspace |
| `⌘J` | 跳到下一個等待中的 session |
| `⌘⇧M` | 開啟／關閉 Rush 遙測與閘門面板（開啟時按 `Esc` 關閉） |

對話框開著時這些按鍵都不作用。這些按鍵不會送給終端機裡的程式。游標在篩選欄位時也一樣作用，`⌘←` `⌘→` 不會拿來移動欄位裡的文字。

設計稿在 `design/main-window.html`（截圖 `design/main-window.png`），來自 Stitch 專案「Hangar Design」。

## 字型

`assets/fonts/` 裡的字型編進執行檔，授權是 SIL Open Font License 1.1（授權全文在字型旁邊的 `*-OFL.txt`）。

- `JetBrainsMono-Regular.ttf`、`JetBrainsMono-Bold.ttf`：
  [JetBrains/JetBrainsMono](https://github.com/JetBrains/JetBrainsMono)，commit
  `19371302b95d218af43299bce79ddbddd0bc364d`。
- `RobotoFlex-Regular.ttf`、`RobotoFlex-Medium.ttf`：**修改過的版本**。原始檔是
  [google/fonts](https://github.com/google/fonts) `ofl/robotoflex` 的可變字型，commit
  `97b86ff6f36da243cc5de16185f9e82eebec2970`，sha256
  `9b523f7d82593df0107173849ebb8c817471a1df4b4fb2c3cbf40cfd810c8281`。用 fontTools 4.66.1 把它固定在
  字重 400 和 500，其他軸維持預設值；字型名稱沒有改。產生的兩個檔案的 sha256：

  - `RobotoFlex-Regular.ttf`：`f71bf5b6a8e603312859347d885a08bd00269903ee2ede675da544c2c553a9e8`
  - `RobotoFlex-Medium.ttf`：`3e680894abc3ac2b018d4d2b42d25c56ecc9dbc8c7b0d0a1b590376d2cf171f1`

  把原始檔存成 `RobotoFlex.ttf` 後執行：

  ```sh
  fonttools varLib.instancer --static --no-recalc-timestamp -o RobotoFlex-Regular.ttf RobotoFlex.ttf wght=400
  fonttools varLib.instancer --static --no-recalc-timestamp -o RobotoFlex-Medium.ttf RobotoFlex.ttf wght=500
  ```

## 執行

```sh
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR=/tmp/cargo-target/hangar-main
CARGO_BUILD_JOBS=2 cap cargo run
```

第一次建置要抓取 Weave、Surface 和 jet-bridge。三個都是 public repo，Cargo 用 HTTPS 抓取，不需要登入。

## CI 與工具鏈

`.github/workflows/ci.yml` 在每個 pull request 和 `main` 的每次 push 執行 `lint` → `test-workspace` → `gate`，
依照 [CI standard](https://github.com/faberline/aw/blob/main/docs/standards/ci.md)。

- 工具鏈版本固定在 `rust-toolchain.toml`，和 `ci.yml` 裡的 `toolchain:` 要一致。只有 rustup 的 `cargo` 會讀這個檔案；
  `PATH` 上先找到別的 `cargo`（例如 Homebrew）時，版本會不同，而且不會有任何提示。
- hangar 用到只有 macOS 才有的系統呼叫，無法在 Linux 上編譯，所以 `lint` 和 `test-workspace` 在 `macos-26`
  runner 上執行，只有 `gate` 在 Linux。private repo 的 macOS 分鐘數比 Linux 貴很多。

## 截圖與自動操作

以 `devtools` feature 建置，並讓 `SURFACE_DEVTOOLS_SESSION` 指向一個還不存在的檔案。
app 會在 loopback 提供 Surface devtools protocol（`Page.screenshot`、`Action.activate`、`Action.fill`）。

```sh
SURFACE_DEVTOOLS_SESSION=/tmp/hangar.session CARGO_BUILD_JOBS=2 cap cargo run --features devtools
```

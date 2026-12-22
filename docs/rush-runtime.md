# rush 執行期目錄：位置、修復與退回

分頁的 shell 是 `rush` 時，rusterm 在啟動分頁前準備好 rush 的執行期目錄，再注入指向它的環境變數。執行中的工作依賴這些檔案，所以它們不能放在 `/tmp`（重開機會清空，macOS 也可能在開機期間刪除舊檔）。

## 位置

| 內容 | 路徑 |
|---|---|
| `shims/`（`rush-agent`、`rush`、`sh`、`bash`、`zsh`，指向目前的 `rush`） | `~/Library/Application Support/rusterm/rush/shims` |
| `bin/`（App 內附 rush 的穩定副本，分頁與 daemon 執行的程式；見 [bundled-rush.md](bundled-rush.md)） | `~/Library/Application Support/rusterm/rush/bin` |
| `rush --daemon` 目錄（`rpc.sock`、`rpc.fifo`、`daemon.lock` 等） | `~/Library/Application Support/rusterm/rush` |

macOS 的 Unix socket 路徑上限是 104 bytes（含結尾的 NUL）。`<daemon 目錄>/rpc.sock` 超過上限時（家目錄路徑很長），只有 daemon 目錄改用 `~/.rusterm/rush`；`shims/` 不動。`rush --daemon` 只有一個 `--dir`，所以 socket 不能單獨搬走。兩者權限都是 `0700`。

路徑含空格。Claude Code 會替 `CLAUDE_CODE_SHELL_PREFIX` 加引號（Bash tool 與 hooks 都實測過）；自己寫的腳本引用 `$RUSH_SHIM_DIR`、`$RUSH_DAEMON_DIR` 時要加雙引號。

表中的 `rusterm` 是通道名稱。Rusterm Preview 使用自己的 `~/Library/Application Support/rusterm-preview/rush`（路徑太長時 `~/.rusterm-preview/rush`），兩個通道不共用 `rush --daemon`。

## 檢查與修復

- 每次啟動或恢復使用 `rush` 的分頁前：shim 不存在、或指向別的執行檔時重新建立（以 rename 原子替換，執行中的分頁不會看到缺檔）；daemon 沒有回應時重新啟動。
- 分頁開著時，每 2 秒做同一個檢查，所以目錄被刪掉後，不必開新分頁或重開 rusterm 就會回來。
- 版本協調（見 [rush-upgrade.md](rush-upgrade.md)）正在交接 daemon 時，檢查只修 shim，不另外啟動 daemon。
- `rush` 換了安裝路徑時，下一次啟動分頁才會改指向新的路徑。

## 退回

shims 建不起來時（例如目錄不可寫，或 `rush` 不是可執行檔），分頁照常啟動，但不注入 `CLAUDE_CODE_SHELL_PREFIX`、`RUSH_SHIM_DIR`、`RUSH_DAEMON_DIR` 與 shim 的 `PATH` 項目，從外層環境繼承到的 rusterm shim 設定也會移除。原因寫到 rusterm 的 stderr（`rusterm: rush shims unavailable: …`）。畫面上沒有額外提示。

## 舊分頁

舊版 Hangar 在這個變更之前啟動的分頁仍使用舊的 `/tmp/hangar-rush-<uid>`，要重新啟動分頁才會換到新位置。

## daemon 的永久狀態

`rush` 只把 `/tmp/hangar-rush-<uid>` 認成舊版 Hangar 的 runtime，並把它的狀態存在 `~/Library/Application Support/Rush/hangar`。新位置的 daemon 把累計值與歷史存在 `<daemon 目錄>/state`，不會讀舊位置的狀態，所以 Gate 上限與統計從新位置第一次啟動開始累計。

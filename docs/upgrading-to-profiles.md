# 升級到含 Profile 的版本

這一版把 `hangard` 協定改為 2，`workspaces.json` 改為版本 2。

## 升級順序

1. 先裝含 [#89](https://github.com/chrischeng-c4/hangar/issues/89) 修正的舊版，並讓它開著，直到 Claude 分頁的 `claude_session_id` 寫進 `workspaces.json`。沒有 ID 的分頁升級後只會開成一般 shell。
2. 在舊版存好工作，停止所有分頁（結束時選 **Stop All & Quit**，或執行 `hangar daemon stop`）。
3. 安裝新版。
4. 打開新版。

若先裝了新版，舊的 `hangard` 仍在執行，新版會顯示 **Daemon update required** 畫面：

- **Close window** 只關視窗，分頁繼續執行。
- **Stop all and update…** 會先確認，確認後停止舊的 `hangard` 與所有分頁，再重新開啟 Hangar。畫面只顯示查得到的數字。

## 降版

- 第一次啟動時，原檔保留為同目錄的 `workspaces.json.v1.bak`，之後寫入版本 2。舊備份不會被覆蓋：已有 `.v1.bak` 且內容不同時（例如降版後又升級），新備份叫 `.v1.bak.2`、`.v1.bak.3`，降版時用編號最大的那一份。0.6.0 讀不了版本 2，會開啟預設視窗，不覆蓋檔案。
- 要降版：結束新版與它的 `hangard`，另存版本 2 的檔案，再把 `.v1.bak` 改回 `workspaces.json`。`.v1.bak` 是升級當下的狀態，之後的變更與新增的 Profile 不在裡面。
- Default 的 `~/.claude` 沒有被搬動或改寫。

## Default 與 `CLAUDE_CONFIG_DIR`

Default 一律使用 `~/.claude`。Hangar 開的每個分頁都先移除啟動 Hangar 時繼承到的 `CLAUDE_CONFIG_DIR`，避免從某個 Profile 的分頁啟動 Hangar 時，Default 用到那個 Profile 的帳號。要讓 Default 用別的資料夾，在 shell 的啟動檔設定它。

## 舊 `hangard` 的停止與沒有回應

- **Stop all and update…** 最多等 30 秒，期間顯示進行中。逾時可以再按一次；daemon 已經停了就直接繼續。
- 停止整個 `hangard`（Stop all、`hangar daemon stop`、SIGTERM）時，每個分頁先收到 SIGHUP，程式有最多 10 秒結束（例如 Claude 存檔約需 2 秒），之後才送 SIGKILL。所有分頁共用這段時間；全部結束就立刻繼續。`hangard` 在分頁都結束後才移除 socket 並結束（#164）。0.6.2 與更早的版本不會等。
- 只關閉單一分頁時，寬限仍是 500 ms。
- 整個停止最多 20 秒。超過時（例如某個程式卡在不可中斷的等待而無法回收）`hangard` 寫一行 log、移除 socket 並結束。由視窗啟動的 `hangard` 沒有保存 log。
- 停止進行中就重新打開 Hangar 時（#175），視窗顯示 **Your tabs are still ending**，不開分頁、不啟動第二個 `hangard`，結束後自動重新開啟；超過 30 秒多一個 **Check again** 與重開 Mac 的提示。一秒內就結束的停止不顯示這個畫面。
- 停止中的 `hangard` 不再接受連線，外面看起來和當掉一樣。所以送出停止的一方（視窗、`hangar daemon stop`）在收到確認後，於 socket 旁寫 `<socket>.stopping`：舊 `hangard`、各分頁的程式、分頁底下名為 `claude` 的行程，各一行行程 ID 與啟動時間。任一個還活著就算還沒結束。
- 看不出來的情況：停止不是由這一版送出（SIGTERM、0.6.2 的視窗或 CLI）。這時沒有紀錄：`hangard` 沒有回應就顯示 **Hangar cannot reach hangard**；在被詢問途中結束就啟動新的，不在視窗內開分頁。0.6.2 會立刻移除 socket 並結束，新版因此立刻啟動新的 `hangard`，仍在結束中的舊程式只靠續接前的檢查（#156）擋住。
- 停止之後才在分頁裡出現的程式，以及不是 `claude` 的背景工作，不在紀錄裡。
- 在舊分頁 shell 裡、與 shell 同一個 process group 而不理會 SIGHUP 的程式，會讓停止等滿 10 秒。有自己 process group 的背景工作（互動 shell 的 `&`）和沒有控制終端的程式，`hangard` 不會等它們，也不會結束它們，停止之後可能仍在執行。
- `hangard` 有在監聽但不回應時，視窗顯示 **Hangar cannot reach hangard**，不在本機另開 shell，避免同一個 Claude 對話被續接兩次。
- 限制：最壞情況下（兩次嘗試，各等 10 秒逾時）視窗約 20 秒才出現。

## 設計稿

視窗「Hangar cannot reach hangard」的畫面在 Claude Design 畫布 [Hangar Design](https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy) 中：

- [無法連線（逾時）](https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy#artboard-Daemon-cannot-reach)

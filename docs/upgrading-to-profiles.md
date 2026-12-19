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

- 第一次啟動時，原檔保留為同目錄的 `workspaces.json.v1.bak`，之後寫入版本 2。0.6.0 讀不了版本 2，會開啟預設視窗，不覆蓋檔案。
- 要降版：結束新版與它的 `hangard`，另存版本 2 的檔案，再把 `.v1.bak` 改回 `workspaces.json`。`.v1.bak` 是升級當下的狀態，之後的變更與新增的 Profile 不在裡面。
- Default 的 `~/.claude` 沒有被搬動或改寫。

## Default 與 `CLAUDE_CONFIG_DIR`

Default 一律使用 `~/.claude`。Hangar 開的每個分頁都先移除啟動 Hangar 時繼承到的 `CLAUDE_CONFIG_DIR`，避免從某個 Profile 的分頁啟動 Hangar 時，Default 用到那個 Profile 的帳號。要讓 Default 用別的資料夾，在 shell 的啟動檔設定它。

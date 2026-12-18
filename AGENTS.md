# Hangar

## macOS 發行通道

Hangar 只維護兩條發行線。每條線只有一個固定安裝位置。產品名稱是 **Hangar**，Profile 是 App 內的帳號與工作區設定。

| 通道 | App 路徑 | Bundle ID | 執行檔與 CLI | 工作區資料夾 |
| --- | --- | --- | --- | --- |
| 正式版 | `~/Applications/Hangar.app` | `com.faberline.hangar` | `hangar` | `~/Library/Application Support/hangar/` |
| 測試版 | `~/Applications/Hangar Preview.app` | `com.faberline.hangar.preview` | `hangar-preview` | `~/Library/Application Support/hangar-preview/` |

- 日常安裝只留正式版。需要並排測試時才安裝 Preview。Beta 也指同一條 Preview 線。更新時沿用該通道的路徑與識別碼，避免產生其他可啟動副本。
- 兩條線的工作區、控制 socket、hangard、Rush 執行目錄和 Hive 儲存分開。兩邊的 Default 都沿用使用者的 `~/.claude/`。切換通道時避免重複續接同一個 Claude 對話。
- 升正式版前，備份原 App 和工作區設定。App 備份用保留 bundle 的 ZIP。打包暫存放在不索引的目錄，完成後清掉本次建立的暫存，避免 Spotlight 出現重複圖示。
- 關閉視窗後仍可能有終端在執行。依使用者的指示保留或停止程序，未獲授權時保留執行中的工作。要求保持關閉時只做離線驗證。
- 依照 [Hangar 發版技能](skills/hangar/SKILL.md) 執行建置、安裝、DMG 打包與清理。各通道的正式指令記載於 [README](README.md#正式版測試版與本機-dmg)。

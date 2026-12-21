# Profile、Workspace 與 Claude Code

核准的設計是 Claude Design canvas [Rusterm Design](https://claude.ai/artifact/1hWafRMdBVZFFcFcoskNNy) 的 **Current: Profiles** 頁（2026-12-19 核准；2026-12-21 以前叫 Profiles，當時同頁的 daemon、重新啟動和啟動畫面已移到 **Current: App lifecycle**）。實作位於 [profile_view.rs](../src/profile_view.rs)、[view.rs](../src/view.rs)、[dialog.rs](../src/dialog.rs) 和 [daemon_upgrade.rs](../src/daemon_upgrade.rs)。這些互動是 Rusterm 的產品選擇。

## 側欄與導覽

| 區域 | 內容 | 行為 |
| --- | --- | --- |
| 固定頂部 | Profile、篩選、排序、新增 Workspace | 一個或至少三個 Profile 時顯示選單。兩個短名稱用單選分段按鈕，旁邊的 `⋮` 開啟管理選單。名稱過長改用選單。選單按鈕上其他 Profile 的等待數寫成 `Work · others: 1 waiting`，避免誤認為目前 Profile 的。鍵盤：選單用上下鍵移動（頭尾循環）、Enter 選取；兩段按鈕用左右鍵移動、Enter 選取。 |
| 可捲動中段 | 釘選與一般 Workspace | 預設每列 50 px，Compact 每列 32 px。捲輪和觸控板只移動清單。鍵盤選取會帶入目前列。 |
| 固定底部 | Pipelines、Settings 等工具 | 列數增加時仍可直接操作。 |
| 分頁資訊 | 自訂 Profile 與登入方式 | 顯示例如 `Work · OAuth`。分頁的登入方式不是 Profile 的預設值時，顯示琥珀色的 `Work · API Key · not default`。按一下進入 Profile settings。 |

`⌘J` 在本 Profile 的工作區之間循環。只有 `⌘⇧J` 會跨 Profile 找下一個等待中的分頁。`⌘P`、`⌘1–9`、`⌘⇧T` 都以目前 Profile 為範圍。其他 Profile 的待處理數字顯示在切換器。通知只揭露 Profile 名稱與狀態，隱藏資料夾、分支、問題和任務摘要。

## 新增與登入

1. 按 Profile 選單的 **Add profile…**，輸入 1 至 48 個字元的名稱。去除前後空白後，名稱不分大小寫且必須唯一。
2. 按 **Create profile** 建立獨立的空白工作區清單。Profile settings 可以稍後再開。在空白畫面可選 **Claude Code settings**、**New workspace** 或 **Copy workspaces…**。
3. 選擇一種或兩種登入方式。分段按鈕只決定新分頁的預設值。

| 選項 | 操作 | 成功與失敗 |
| --- | --- | --- |
| 企業或個人 OAuth | 按 **Sign in**，在獨立終端完成 `claude auth login`。可按 **Cancel** 或 `⌘W` 中止。 | CLI 結束後執行 `auth status --json`，回到原 Profile 顯示結果。登入終端不會加入分頁、復原清單、控制介面或磁碟快照。 |
| Anthropic API key | **Add or replace…** 開啟 macOS 安全輸入框，再按 **Verify & Save**。 | 以官方 Models API 驗證。成功後存入該 Profile 的鑰匙圈項目。失敗保留舊值。 |
| 分頁覆寫 | 按 **New tab with…** 或右鍵按分頁列的 `+`，再選 **OAuth** 或 **API Key**。 | 一個分頁只綁定一種來源。預設值改變、復原或重啟時沿用原綁定。來源不符時啟動器會顯示錯誤。 |

Default 沿用 `~/.claude`。每個新增的 Profile 使用 `~/.rusterm/profiles/<id>/claude`。同一 Profile 的兩種登入方式共用設定和歷史。要分隔個人與公司歷史，請使用不同 Profile。API key 僅在受管理的 Claude 啟動中透過 `apiKeyHelper` 取用，設定檔不包含 key。切換 Profile 不會停止其他 Profile 的工作。

## 登入狀態

每種登入方式一列，前面有色點。檢查進行中兩列都保留，按鈕停用。

| 文字 | 色點 | 意義 |
| --- | --- | --- |
| `OAuth · Signed in`、`API key · Verified` | 綠 | 這個視窗的最後一次檢查通過 |
| `OAuth · Not signed in` | 琥珀 | 檢查失敗、已登出，或 Profile 還沒設定過。**Sign out** 停用。 |
| `OAuth`、`API key` | 灰 | 這個視窗還沒檢查過，或沒有 key。確定沒有 key 時 **Remove key** 停用。 |
| `… · Checking…` | 藍 | 檢查中 |

預設方式還不能用時，**New tabs** 顯示琥珀色的 `needs setup`。移除 Profile 的確認按鈕是紅色。登入畫面在視窗控制鈕下方保留空間。

## 更新時舊的 rustermd 還在

顯示舊 daemon 的分頁數、**Close window**（不停止任何東西）和 **Stop all and update…**。確認框寫出有 Claude session ID 可續接的分頁數；其他分頁是否在執行 Claude 無從得知，直接寫明。查不到的數字不顯示。見[升級步驟](../docs/upgrading-to-profiles.md)。

## 管理和繼承

- **Copy workspaces…** 可切換來源、篩選並全選。依實際資料夾去重，複製名稱、路徑、釘選、分頁排序、worktree 位置與工作區層的功能設定。新分頁使用目的 Profile 的預設登入。共用路徑會共用檔案修改。
- Auto-Ask 的優先順序為 Tab → Workspace → Profile → App。前三層都能選 Inherit、On、Off。App 只有 On、Off。詳見 [Auto-Ask](../docs/auto-nudge.md)。
- **Rename** 保留 ID。**Remove profile** 需要再次確認。有執行中的終端、暫存程序或未完成的 Pipeline 時先阻擋。移除保留 Claude 檔案和鑰匙圈項目。Default 無法改名或移除。
- **Workspace settings → Worktree location** 的 Grouped 預設建立 `spec-platform/main-wt/wt-probe`。選 Alongside 則建立 `spec-platform/wt-probe`。既有目錄必須是同一 repo 註冊的 linked worktree，且符合指定分支。Workspace settings 在選項下方顯示 `New worktree: …/<name>`（資料夾不是 repository 時不顯示）。

## 驗收

[介面測試](../tests/profiles.rs) 覆蓋 20、50、100 個 Workspace，視窗高度 420、570、720 px，包含頂底固定、首尾列可達、切換密度和跨 Profile 跳轉。[控制介面測試](../tests/control.rs) 用隔離目錄和測試 CLI 驗證取消、登入、重啟與錯誤處理。真實 OAuth 與鑰匙圈授權提示需要在具備測試帳號的 macOS 互動環境驗收。

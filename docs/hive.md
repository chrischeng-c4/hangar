# Hive 本機工作流

> **尚未正式推出，預設關閉。** 一般的 Rusterm 不會顯示 Pipelines 和 Agent profiles，也會停用 `rusterm pipeline` 與對應的 MCP 工具。請用 [`scripts/hive-preview`](#與舊版一起試用) 試用。這個入口會設定 `RUSTERM_HIVE=1`，GUI、CLI、MCP 和 `rustermd` 都要帶有這個設定。

在 Claude Code、Codex 或 Antigravity 裡提交一次工作。Rusterm 的背景程序 `rustermd` 會記住每一步，依照相依關係派工、整合變更、執行測試和檢查審查結果。關閉提交者的對話或選擇 **Detach** 後仍會繼續。

這一版交付本機 Git worktree 和 commit。內建的 `crew-ship-local` 涵蓋規劃、規格、開發、測試和審查。正式的 GitLab MR、合併、部署、UAT、回滾與 Claude Design 仍走既有的 `crew-ship`。原來的 Skill、Workflow 和 Mod 都會保留。

## Rusterm Profile 與 Agent profiles

側欄的 Rusterm Profile 決定工作區與 Claude Code 登入方式。專案的 **Agent profiles** 設定每個角色使用的 CLI、模型和並行上限。兩種設定各自保留。

從 Rusterm 分頁提交時，Claude 工作沿用該分頁的 Profile ID 和登入方式。重試、重新連線或切換側欄都不會改用其他登入方式。專案若指定 Claude 的 `config_dir`，則依該目錄的設定執行。Codex 和 agy 保持既有行為。每個 Rusterm Profile 只列出自己的執行紀錄，同一個提交鍵可以分別用在個人和公司 Profile。

## 與舊版一起試用

若本機已經在執行另一版 Rusterm，可以在這個 repo 執行 `cargo build --release --locked` 後用 `./scripts/hive-preview` 開啟獨立的新版視窗。它使用自己的 daemon、分頁配置和 Hive 紀錄，並用 zsh 避免和現有 Rush 的背景程序共用設定。從同一個入口執行 CLI 或啟動 MCP 就能連到這個視窗。

```sh
./scripts/hive-preview pipeline --help
./scripts/hive-preview pipeline list
./scripts/hive-preview mcp
```

試跑資料位於 `~/Library/Application Support/rusterm-hive/`。一般安裝使用另外的資料目錄。關閉視窗時可以選擇保留背景工作，或在確認工作已經完成後停止這個試跑實例。

## 第一次設定

1. 確認專案是你信任的 Git checkout，至少有一個 commit。開啟該專案的分頁，選 **Settings → Agent profiles**。選一個已在本機登入的 CLI 作為全部角色的預設值。
2. 在 **Roles and checks** 點選角色對應的 Profile。只有 Claude 登入時，所有角色都可以設為 Claude。輸入 `project-tests` 的參數陣列，例如 `["cargo","test","--locked","--offline"]`。只有可信任的專案才應啟用自動測試。
3. 按 **Save profiles** 儲存設定。在各個 Profile 按 **Check login**，確認背景程序也能使用原版 CLI 的登入。
4. 從側欄 **Pipelines** 看進度，選擇任務後按 **Details** 查看每次回報。需要人工決定時，輸入補充資訊再按 **Resume**。

也可以在 checkout 用 CLI 初始化。同一個 checkout 只能初始化一次。下列範例選 Claude 作為預設值，測試指令請依專案調整。

```sh
rusterm pipeline init --provider claude -- cargo test --locked --offline
rusterm pipeline profiles
rusterm pipeline profiles --probe claude
rusterm pipeline submit --template crew-ship-local --goal '修正搜尋框的中文輸入，加入回歸測試' --key ime-fix-1
rusterm pipeline list
```

所有指令都輸出 JSON。`init`、`profiles` 和 `submit` 預設使用目前目錄所屬的 Git checkout，可用 `--project <folder>` 指定。沒有傳測試指令時，含 `Cargo.toml` 的 checkout 預設使用上述 Cargo 指令。其他專案可以先執行唯讀任務。

## 讓 Agent 提交流程

三種 CLI 都能呼叫 `rusterm pipeline`。支援 MCP 的 Agent 也可以透過本機 stdio server `rusterm mcp` 使用 [七個 pipeline 工具](control-plane.md#exposed-mcp-tools-34-tools)。MCP 不需要控制 GUI 分頁，也不提供編輯 Profile 或執行任意 shell 的工具來設定流程。

以下工作會先產生規格，平行開發兩部分，再測試和審查整合後的結果。可將 JSON 存為 `pipeline.json`，執行 `rusterm pipeline submit pipeline.json --key login-1`。輸入檔名為 `-` 時從 stdin 讀取。

```json
{
  "name": "login",
  "goal": "Add a login form and validate credentials on the server",
  "tasks": [
    {"id": "spec", "role": "sa", "prompt": "Define the request and error contract."},
    {"id": "backend", "role": "dev", "needs": ["spec"], "prompt": "Implement the server changes and tests."},
    {"id": "frontend", "role": "dev", "needs": ["spec"], "prompt": "Implement the form and client tests."},
    {"id": "test", "check": "project-tests", "needs": ["backend", "frontend"]},
    {"id": "review", "role": "reviewer", "needs": ["test"]}
  ]
}
```

MCP 的 `rusterm_pipeline_submit` 收到的參數為 `{"project":"/absolute/checkout","key":"login-1","pipeline":{...}}`。使用模板時，將 `pipeline` 改成 `"template":"crew-ship-local","goal":"..."`。第一次提交後保存回傳的 `id`。遇到斷線時，使用同一個 key 和相同內容可以取回同一筆工作。省略 key 會產生新的識別碼。

- 每個流程有 1 至 64 個任務，大小上限 256 KiB。識別碼和 key 可使用 1 至 64 個英數字、底線或連字號。
- 每一步填 `role` 或 `check` 其中一個。不可提供任意程式、環境變數、憑證或權限覆寫。每個依賴都必須存在，不可重複或形成循環。
- 有寫入任務時，至少需要一個測試和一個審查。所有測試和審查都必須直接或間接等待全部寫入任務。要先測試再審查時，像範例一樣讓審查依賴測試。
- 任務從提交時的 Git HEAD 起算，**不含未提交的檔案**。Worker 取得目標、角色說明、自己的 prompt、上游回報與退回原因。Rusterm 會建立分離 HEAD 的 worktree，並用 Git 整合已完成的變更。平行修改需要 Git 2.38 以上的 `merge-tree --write-tree`。
- Worker 回報的 `status` 為 `done`、`reject` 或 `blocked`，並附上 `summary`。Rusterm 同時檢查程序狀態、完成事件、結構化結果和 Git 狀態。唯讀角色不能交回變更。寫入角色要交付實際改動，由 Rusterm 在本機建立 commit。
- 測試失敗或審查退回時，Rusterm 會把錯誤和整合後的 diff 交給最近派出的成功寫入角色，重新跑所有驗收和受影響的下游工作。最多兩輪修正，`resume --answer` 給過的決定會一直保留。測試只要有執行並以非零狀態結束就算失敗。無法執行、缺少登入、權限被拒、額度耗盡、合併衝突或回報不完整時暫停。

## 查看與恢復

```sh
rusterm pipeline status <run-id>
rusterm pipeline pause <run-id>
rusterm pipeline resume <run-id> --answer 'Use the existing API contract'
rusterm pipeline cancel <run-id>
```

- `pause` 停止新派工，已開始的工作仍可完成。`resume` 等執行中的 Worker 結束後才能使用，`--answer` 選填。恢復會從已整合的版本重試未完成的任務，保留先前失敗的 worktree 供檢查。衝突時可在答覆中提供修改方向。
- `cancel` 結束流程並要求停止其 Worker 程序群組。取消後不能直接恢復。健康的 `rustermd` 收到關閉要求時會停止工作。下次啟動會暫停上次被中斷的任務，待人確認後才重試。若背景程序被強制結束，先檢查有無殘留程序和已產生的副作用。
- `status` 的 `attempts` 包含各次任務、所選 Profile、回報、時間、版本和 worktree 路徑。已完成的乾淨暫用 worktree 會釋放。通過且有變更時，`result` 指向保留的整合 worktree，`head` 是其 SHA。可用 `git diff <base> <head>` 審查變更。流程只建立本機 `refs/rusterm/hive/<run-id>` 保留版本，不推送。
- `list` 顯示最近 100 筆，優先顯示執行中和暫停的工作。選擇 **Copy ID**、**Copy SHA** 或 **Copy worktree path** 可帶回終端使用。

## 本機設定與資料界線

**Copy settings path** 或 `rusterm pipeline profiles` 可取得設定檔路徑。每個 checkout 依實際完整路徑選取設定。進階設定可在該 JSON 檔中加入命名的 Profile、角色、測試，以及 `templates` 中的自訂流程。模板的值和上面的流程 JSON 格式相同。修改設定的工作會套用到新提交，執行中若偵測到設定不同會暫停，避免悄悄切換帳號。

| 欄位 | 用途 |
| --- | --- |
| `profiles.<name>` | `provider` 是 `claude`、`codex` 或 `agy`，`binary` 是官方 CLI 的絕對路徑，`model` 留空沿用 CLI 預設，`max_parallel` 是該專案裡此 Profile 的上限 |
| `config_dir` | Claude 使用 `CLAUDE_CONFIG_DIR`，Codex 使用 `CODEX_HOME`。agy 使用原版 CLI 的本機登入，這一版不支援覆寫它的帳號目錄 |
| `roles.<name>` | 綁定 `profile`、`access`（`read`、`write` 或 `review`）和選填的 `instructions` |
| `checks.<name>` | 由你核准的可執行檔和參數陣列，以 argv 直接執行。使用 shell 時請特別注意程式碼和參數來源 |
| `max_parallel` | 該專案所有 run 共用的同時執行上限，預設 3。每個 Profile 預設 2。整個 daemon 最多 16 |
| `timeout_seconds` | 每次 CLI 任務或測試的時間上限，預設 1800 秒 |

`rustermd` 預設把設定、SQLite 紀錄和工作目錄放在 `~/Library/Application Support/rusterm/hive/`。自訂 `RUSTERM_PTY_SOCKET` 的 daemon 使用獨立的子目錄。測試環境也可以在啟動 daemon 時指定絕對路徑 `RUSTERM_HIVE_HOME`。GUI、CLI、MCP 必須連到同一個 daemon。更新時若舊 daemon 仍在執行，請先保存進行中的工作，在方便的時候重新啟動；**Detach 會保留舊 daemon**。

Rusterm 透過原版 CLI 的登入檢查取得可用狀態，並以最小環境啟動 Worker。請在原版 CLI 完成登入。不要把密碼、token、私鑰或機密資訊填入任務、指令、輸入欄位或回報。SQLite 會保留任務和回報。授權資料由各 CLI 管理。Profile 無法取代作業系統的使用者隔離，請只在可信任的單人環境使用。

本機測試透過 macOS `sandbox-exec` 限制網路與檔案寫入，建置輸出應寫入工作目錄或 `TMPDIR`。測試產生的未追蹤檔案會隨暫用 worktree 清除，改動已追蹤的檔案則會暫停流程。Agent 依各家 CLI 的權限和沙箱執行。雲端模型仍可能接收程式碼。公司專案請使用公司允許的服務、帳號和資料設定。參閱 [Claude Code 使用規範](https://code.claude.com/docs/en/legal-and-compliance)、[Codex 非互動模式](https://learn.chatgpt.com/docs/non-interactive-mode) 和 [Antigravity 條款](https://antigravity.google/terms/)。

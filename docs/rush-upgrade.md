# Rusterm 與 Rush 升級

## 配對的 Rush 版本

Rusterm 與 Rush 的配對記錄在根目錄的 `rush.pair`，只有兩行：

    tag=v0.8.1
    commit=f74effda17ee3d00f963d30d1181c064699d6286

- `tag` 是 Rush 的發行標籤，`commit` 是該標籤指向的完整 commit id。比對的是標籤指向的 commit，不是標籤物件，所以輕量標籤與附註標籤都能用（`git rev-parse <tag>^{commit}` 的結果）。
- 改配對是一般的 pull request。升版的 PR 必須同時更新 `rush.pair`，而且 Rush 自己的 Cargo 版本也要是同一個號碼。
- **從 0.7.0 起，兩者使用同一個版本號。** Rusterm `0.X.Y` 對應 Rush `v0.X.Y`，`tag` 必須等於 `v` 加上 Rusterm 的版本，腳本不符時拒絕安裝。在 0.7.0 之前，`tag` 直接寫出 Rush 標籤。目前的配對是 `v0.8.1`。
- 兩個 repo 都以同一個號發行，即使其中一方沒有其他改動。順序是先為 Rush 打標籤（在 Rush 的 `main` CI 通過後），再在 Rusterm 記錄 commit 並發行。
- 已發布的標籤不移動。Rush 需要修正時，兩邊一起發下一個版本號。
- 通訊協定版本（`protocol_version`）獨立於版本號，只在通訊協定改變時增加。

## 安裝流程

`scripts/bundle-app.sh` 不需要使用者準備 Rush checkout。所有 git 呼叫都在不讀取系統與使用者設定、不執行 hook 與 fsmonitor 的環境下進行。

1. 讀取 `rush.pair`。若版本 ≥ 0.7.0，確認 `tag` 等於 `v<Rusterm 版本>`。
2. 取得快取的 Lock：`~/Library/Caches/rusterm/rush/.lock` 這個檔案由 macOS 的 `lockf` 持有，防止兩個安裝同時使用快取。另一個安裝仍在執行時等待，超過時間就停止並說明。程序結束或當機時系統會自動釋放，不會留下過期的 Lock；這個檔案保留，不會被刪除。
3. 在 `~/Library/Caches/rusterm/rush/rush.git` 保存 bare repository，裡面只有 git 物件。每次執行都重寫它的設定。`commit` 缺少時才抓取，抓取後向遠端查詢 `tag` 指向的 commit（以 commit 比對，不比對標籤物件）。不一致就拒絕。
4. 每次安裝都在 `~/Library/Caches/rusterm/rush/work/` 底下的 `.new.*` 暫存資料夾建立新的工作目錄：從 bare repository 複製（不借用硬連結），再 checkout 記錄的完整 commit，確認 HEAD 相同，且沒有任何已修改、未追蹤或被忽略的檔案。全部通過後才改名為 `work/rush`，所以中斷的安裝不會留下 `work/rush`；上次中斷留下的 `.new.*` 會在拿到 Lock 後清除。上一次建立的 `work/rush` 會先被移除；由 rusterm 以外建立的目錄會被拒絕。
5. 工作目錄的上層不可有 `.cargo/config.toml` 或 `.cargo/config`，否則停止（使用者自己的 `~/.cargo` 不在此限）。
6. 用 `cargo build --locked` 建置，安裝前再以 `rush --version --json` 核對版本、commit、乾淨狀態與通訊協定版本。

鎖在整個編譯期間都持有，第二個安裝等 60 秒（`RUSTERM_RUSH_LOCK_WAIT`）後會停止並說明。cargo 編譯仍使用使用者自己的環境變數和 `~/.cargo/config.toml`。

以上任一步失敗時，腳本在替換任何執行檔之前停止，並印出原因。已經抓取並核對過的 commit 不需要網路，直接使用；若網路不通又沒有已核對的 commit，安裝停止。

用 `./scripts/bundle-app.sh --prepare-rush` 只執行第 1 至 4 步並印出資料夾路徑，不建置。

Rush 也在 app 內（`Contents/Helpers/rush`，見 [bundled-rush.md](bundled-rush.md)）。`--app-only`、`--preview` 與 `--stage-dir` 都會建置並核對配對的 Rush 放進 app，只是不安裝 `~/.local/bin/rush`；這時也需要 Rush 的原始碼（快取中已有核對過的 commit 時不需要網路）。

開發用的覆寫仍然有效，輸出會說明配對已被覆寫：

- `RUSH_DIR=<路徑>`：改用指定的 Rush checkout。不指定 `RUSH_SHA` 時，預期 commit 為該 checkout 的 HEAD，且不檢查標籤。
- `RUSH_SHA=<commit>`：改抓取指定的 commit，不檢查標籤。
- `RUSH_REMOTE=<網址或路徑>`：改用其他遠端（測試用）。
- `RUSTERM_RUSH_CACHE=<目錄>`：改用其他快取目錄（測試用）。

    bash scripts/bundle-app.sh
    rusterm --version --json
    rush --version --json

確認 expected_rush_sha 與 Rush git_sha 相同。expected_rush_tag 去掉開頭的 `v` 後，與 Rush 的 version 相同。App Settings 顯示執行檔及 daemon 版本。星號表示工作區有修改。若出現「Restart required · rustermd」，舊的服務無法協調更新。待所有 PTY 工作結束後，依原本的服務管理流程更新 rustermd。只重開 GUI 可能會連回原本的服務。

## 首次從舊版升級

先安排安靜時段並暫停提交新工作，特別是 GitHub、GitLab 與雲端 API 請求。舊協定無法列出處理中的 HTTP 工作。以下步驟限原本使用舊版 Hangar 預設 runtime 的使用者。

1. 執行 `python3 scripts/rush-migrate.py`。工具透過本機 socket 檢查 daemon PID、Gate、session 與呼叫數，連續 10 秒無變動才保存私有備份。忙碌時稍後重試。
2. 用 `ps -p <PID> -o command` 確認回報的 PID 是該 runtime 的 Rush daemon。確認沒有執行中的工作後，由管理者手動對這個程序送 SIGTERM。保留舊版 Hangar 的 `hangard` 與所有 PTY。工具本身不會傳送 signal。
3. 執行 `python3 scripts/rush-migrate.py --start`。工具確認舊鎖已釋放、最終快照符合備份，然後啟動新版並核對匯入結果。若快照已改變，保留原始備份，人工核對最終 stats.json 後再決定如何匯入。
4. 以 `rush stats --dir /tmp/hangar-rush-$(id -u) --json` 核對 legacy、state_ok、Gate 上限及累計值。歷史查詢從新版初次啟動開始。

以上步驟只處理舊版 Hangar 在 `/tmp` 啟動的 daemon。現在的 Rusterm 在 `~/Library/Application Support/rusterm/rush` 啟動自己的 daemon，不會匯入這裡保存的計數（見 [rush-runtime.md](rush-runtime.md)）。

## 後續自動更新

RushBridge 每 30 秒比對已安裝版本、發行清單與 daemon。Rush 沒有及時回答版本時，保留原本的升級狀態，2 秒後再問，之後間隔加倍，最長 30 秒。還沒有狀態，或連續約 30 秒都沒有回答時，顯示 Unavailable。Update pending 表示等待連續閒置 10 秒。若缺少相符的 rush.previous、協定或 schema 不相容，顯示 Restart required。候選程序在 5 秒內通過版本與 checkpoint 驗證後才接受工作。失敗時嘗試啟動上一版 daemon，安裝的 client 保留新版，面板顯示 Mismatch。App Settings 開啟時也會問新分頁使用的 Rush 是哪一版。daemon 已有升級狀態，而這個 Rush 已知不是配對的 commit 時，顯示 Mismatch。還在詢問，或問了兩次都沒有及時回答時，顯示上述已知的升級狀態（#338）。查看 runtime 內的 upgrade-error 記錄。排除問題後重新部署新的 SHA，保留錯誤記錄供追查。

遙測面板只在開啟時查詢歷史，預設最近 30 個 UTC 分鐘，每 10 秒更新。亮色標示升級，陰影標示缺口。Gate 和 session 為即時值，命令形式為累計值。較舊的 daemon 只提供累計統計。

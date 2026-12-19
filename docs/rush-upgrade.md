# Hangar 與 Rush 升級

用乾淨的 Rush checkout 與指定的完整 SHA 執行發行腳本。兩個二進位檔都通過驗證後才安裝。重新使用建置產物時也要傳相同的 SHA。打包沿用此 checkout 的建置目錄與簽章身分。Rush 使用固定識別碼 com.faberline.rush，簽章後再核對版本。可用 scripts/bundle-app.sh --print-sign-identity 預查，顯示 adhoc 時 macOS 可能重新詢問權限。

    RUSH_SHA="$(git -C ../rush rev-parse HEAD)" bash scripts/bundle-app.sh
    hangar --version --json
    rush --version --json

確認 expected_rush_sha 與 Rush git_sha 相同。App Settings 顯示執行檔及 daemon 版本。星號表示工作區有修改。若出現「Restart required · hangard」，舊的服務無法協調更新。待所有 PTY 工作結束後，依原本的服務管理流程更新 hangard。只重開 GUI 可能會連回原本的服務。

## 首次從舊版升級

先安排安靜時段並暫停提交新工作，特別是 GitHub、GitLab 與雲端 API 請求。舊協定無法列出處理中的 HTTP 工作。以下步驟限原本使用預設 Hangar runtime 的使用者。

1. 執行 `python3 scripts/rush-migrate.py`。工具透過本機 socket 檢查 daemon PID、Gate、session 與呼叫數，連續 10 秒無變動才保存私有備份。忙碌時稍後重試。
2. 用 `ps -p <PID> -o command` 確認回報的 PID 是該 runtime 的 Rush daemon。確認沒有執行中的工作後，由管理者手動對這個程序送 SIGTERM。保留 hangard 與所有 PTY。工具本身不會傳送 signal。
3. 執行 `python3 scripts/rush-migrate.py --start`。工具確認舊鎖已釋放、最終快照符合備份，然後啟動新版並核對匯入結果。若快照已改變，保留原始備份，人工核對最終 stats.json 後再決定如何匯入。
4. 以 `rush stats --dir /tmp/hangar-rush-$(id -u) --json` 核對 legacy、state_ok、Gate 上限及累計值。歷史查詢從新版初次啟動開始。

以上步驟只處理舊版 Hangar 在 `/tmp` 啟動的 daemon。現在的 Hangar 在 `~/Library/Application Support/hangar/rush` 啟動自己的 daemon，不會匯入這裡保存的計數（見 [rush-runtime.md](rush-runtime.md)）。

## 後續自動更新

RushBridge 每 30 秒比對已安裝版本、發行清單與 daemon。Update pending 表示等待連續閒置 10 秒。若缺少相符的 rush.previous、協定或 schema 不相容，顯示 Restart required。候選程序在 5 秒內通過版本與 checkpoint 驗證後才接受工作。失敗時嘗試啟動上一版 daemon，安裝的 client 保留新版，面板顯示 Mismatch。查看 runtime 內的 upgrade-error 記錄。排除問題後重新部署新的 SHA，保留錯誤記錄供追查。

遙測面板只在開啟時查詢歷史，預設最近 30 個 UTC 分鐘，每 10 秒更新。亮色標示升級，陰影標示缺口。Gate 和 session 為即時值，命令形式為累計值。較舊的 daemon 只提供累計統計。

# App 內附的 Rush（#207）

2026-12-22 的決定：配對的 `rush` 是 `Rusterm.app` 的一部分。安裝 Rusterm（包含從 DMG 安裝）就有 `rush`。本文寫下 issue 列出的待定事項與理由。

## 放在哪裡與怎麼簽章

- App 內路徑：`Rusterm.app/Contents/Helpers/rush`（Preview 相同）。`Helpers` 是 bundle 內放輔助執行檔的位置，也不會與 `Contents/MacOS` 的主程式混在一起。
- 先以固定 identifier `com.faberline.rush` 簽 `rush`，再簽 app。簽 app 時**不用** `--deep`：`--deep` 會重新簽內層程式，把 identifier 換掉。
- 所有建置通道（正式版、`--app-only`、`--preview`、`--stage-dir`）都從 `rush.pair` 建置 rush、核對版本與 commit 後放進 app。`--app-only` 與 `--preview` 現在只表示「不安裝 `~/.local/bin/rush`」。
- 正式版安裝仍然安裝 `~/.local/bin/rush`，供 Rusterm 以外使用。

## 分頁用哪一個 shell

順序：`RUSTERM_SHELL`、app 內的 rush、`~/.local/bin/rush`、`PATH` 上的 `rush`、`$SHELL`。所以配對一定相符。結果：之後手動更新 `~/.local/bin/rush` 不再影響 Rusterm 的分頁。

### 分頁使用的是一份穩定的副本

分頁、shim 與 `rush --daemon` 不直接指向 app 內的檔案，而是指向它的副本：

    ~/Library/Application Support/<通道>/rush/bin/<rush commit>/rush

第一次需要時從 `Contents/Helpers/rush` 複製（寫入暫存檔後改名），同一資料夾寫 `rush.sha`。原因：

- **更新 app 時仍有分頁在跑**：舊分頁的路徑不會消失、也不會換成別的檔案。覆蓋安裝或拖曳取代 app 都不影響它。
- **直接從 DMG 或 macOS 的隨機唯讀位置（App Translocation）啟動**：app 的路徑不穩定，副本的路徑不變，退出 DMG 後分頁仍可用。
- 只複製檔案內容，副本不帶 quarantine 屬性；這份檔案來自使用者已經開啟、簽章完整的 app。

舊版本的副本不自動刪除（每份約 4–5 MB），因為舊分頁可能仍在使用。複製失敗時（例如磁碟已滿）寫一行訊息到 stderr，改用順序中的下一個。不在 app bundle 內執行（`cargo run`）時沒有內附的 rush，順序與以前相同。

### daemon 換版

沿用現有的版本協調（[rush-upgrade.md](rush-upgrade.md)）：daemon 閒置時交接，失敗時退回。為此每個副本資料夾另放 `rush.previous`：上一個使用的副本；第一次則取 `~/.local/bin/rush` 或 `~/.local/bin/rush.previous` 中與新版不同的那一個。找不到相符的上一版時，面板顯示 Restart required，舊 daemon 照常工作，不會停止或失敗。

## 分頁裡輸入 `rush`

shim 資料夾加上 `rush` 連結，指向分頁使用的同一份程式。Rush 啟動時固定把 `RUSH_SHIM_DIR` 放在 `PATH` 第一位（即使 login shell 之後又前置 `~/.local/bin`），所以分頁裡的 `rush` 就是分頁的 shell，Rush 不需要修改。開新分頁後 shim 指向最新的版本，與現在原地升版時一樣。

尋找 `PATH` 上的 `rush` 時略過 rusterm 的 shim 資料夾，避免 shim 指向自己。

## `rusterm` 指令

不在本次範圍。DMG 安裝後 `rusterm` 不在 app 外的 `PATH` 上，與現在相同；要不要提供安裝指令或分頁內的 shim 另開 issue 決定。

## 授權文字

`Contents/Resources/Licenses/`：

- `rusterm-LICENSE`、`rush-LICENSE`（兩者皆 MIT）。
- 內嵌字型的授權（JetBrains Mono、Roboto Flex 的 OFL；Surface 的 Noto CJK 與 Tuffy）。
- `THIRD-PARTY.txt`：打包時依 `cargo metadata` 收集兩邊相依 crate 的 `LICENSE*`／`NOTICE*`／`COPYING*`；沒有檔案的 crate 列出名稱與 SPDX 標示。離線產生，不需要額外工具。

理由：散布二進位檔時，MIT、Apache、OFL 等都要求附上原文。

## 二進位檔不含建置者的家目錄路徑

建置 rusterm 與 rush 時以 `--remap-path-prefix` 改寫家目錄、`CARGO_HOME` 與原始碼資料夾（用 `CARGO_ENCODED_RUSTFLAGS`，路徑含空格也可），C 程式碼用 `-ffile-prefix-map`。簽章前腳本檢查兩個執行檔；仍含家目錄路徑就停止，包含 `--skip-build` 使用的既有檔案。

## 使用者看得到的文字（待核准）

| 位置 | 現在 | 建議 |
|---|---|---|
| 分頁上方的提示 | rush was not found at ~/.local/bin/rush or on PATH. This tab uses {shell}. | rush was not found in the app, at ~/.local/bin/rush or on PATH. This tab uses {shell}. |
| 開分頁失敗的錯誤 | no rush in ~/.local/bin/rush or on PATH, … | no rush in the app, in ~/.local/bin/rush or on PATH, … |

版面與元件不變。

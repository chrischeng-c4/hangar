# rustermd 的開檔上限

macOS 給從 Finder 或 Dock 啟動的 App 的 soft limit 是 256 個檔案，`rustermd` 由 App 啟動，會繼承它。每個分頁在 `rustermd` 裡固定占 3 個檔案：PTY 的兩端和一個 kqueue。所以不調整時，開到約 82 個分頁就會出現 `Too many open files (os error 24)`（issue #192）。

## 行為

- `rustermd` 啟動時把自己的 soft limit 提高到 1024；hard limit 較低時提高到 hard limit。原本就較高時不變。hard limit 永遠不改。
- 分頁的程式、Hive 的 worker 和由 `rustermd` 啟動的 `rush --daemon`，仍使用 `rustermd` 啟動時得到的上限。
- 無法提高時，`rustermd` 照常啟動，並把原因寫到 stderr。

## 理由

- **1024**：約可開 338 個分頁，是原本的四倍，日常使用足夠。這個值由使用者決定。要開更多時，改 `src/open_files.rs` 的 `WANTED`；macOS 一台最多 511 個 PTY（`kern.tty.ptmx_max`），全部開滿約需 1,550 個檔案。
- **不傳給子程式**：上限是使用者環境的一部分，Rusterm 不替分頁決定。需要更高上限的 shell 可以自己執行 `ulimit -n`。
- **只改 `rustermd`**：視窗不持有 `rustermd` 分頁的 PTY，用量不隨分頁增加。若視窗先提高自己的上限，`rustermd` 就無法得知原本的值。連不上 `rustermd` 而由視窗自己執行分頁時，仍受 256 限制。

新的上限在 `rustermd` 重新啟動後才生效。

實作在 `src/open_files.rs`，測試在 `tests/open_files.rs`。

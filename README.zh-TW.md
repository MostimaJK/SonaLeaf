<p align="center"><img src="apps/desktop/assets/studio/app.png" width="76" alt="SonaLeaf"></p>
<h1 align="center">SonaLeaf · 聲頁</h1>
<p align="center"><a href="README.md">English</a> · <a href="README.zh-TW.md">繁體中文</a></p>

在 Windows 上分別確認電腦與麥克風的聲音，錄完就能在同一個地方回聽、看逐字稿、整理筆記。錄音與回放不需登入，也不必先安裝 AI 模型。

**[下載 Windows x64 版 1.0.0](https://github.com/MostimaJK/SonaLeaf/releases/download/v1.0.0/SonaLeaf-1.0.0-windows-x64.zip)** · [SHA-256 校驗碼](https://github.com/MostimaJK/SonaLeaf/releases/download/v1.0.0/SHA256SUMS.txt) · [版本說明](https://github.com/MostimaJK/SonaLeaf/releases/tag/v1.0.0)

![聲頁錄音台，可分別控制電腦聲音與麥克風](docs/screenshots/desk.png)

## 錄下第一場會議

1. 將 ZIP 完整解壓縮到非系統磁碟上可寫入的資料夾，例如 `D:\SonaLeaf`。保留同一資料夾內的 DLL，按兩下 **SonaLeaf.exe**。
2. 開啟會議軟體，讓主視窗保持可見。聲頁會嘗試辨識會議程式，開始前請確認選取的音源。
3. 指定單一應用程式時，會一併擷取其子程序的聲音，瀏覽器可能包含多個分頁。「全部電腦聲音」也會錄到通知與其他程式。想隨手記下靈感時，只開麥克風即可。
4. 取得與會者同意後，趁對方說話時試音 8 秒，確認每個已啟用的音源都有反應。試音不會儲存音訊。
5. 手動開始錄音。畫面會顯示最近 8 秒的電腦聲音與麥克風音量。首次使用新設備時，建議先錄一小段，停止後回聽確認。

已有音檔時，點選「匯入音訊」進入錄音庫，每次可拖入一個檔案，例如 MP3 或 WAV。

## 從錄音整理成筆記

語音轉文字與摘要可以分開設定。下載多語版 Whisper 模型後，即可在錄音結束後於本機產生逐字稿，也可以自行指定語音服務。摘要可連接 Ollama 等本機服務，或使用相容的 API。免安裝版未附語音模型、語言模型或 API 金鑰。使用外部服務時，對應的音訊或文字會傳送給該服務。

![會議提醒、語音轉寫與摘要設定](docs/screenshots/settings.png)

*截圖為 1.0.0 版的簡體中文介面。*

## 儲存與搬移

| 內容 | 程式目錄下的預設位置 |
| --- | --- |
| 資料庫、筆記與摘要 | `Data/library.sqlite` |
| 錄音與復原檔案 | `Data/Recordings/sessions/` |
| 本機模型與下載快取 | `Models/` 和 `Downloads/` |
| 匯出檔案 | `Exports/` |

可在「設定 → 隱私與資料」調整儲存位置。搬移既有錄音前，先停止錄音並備份，再將完整的 `sessions` 資料夾複製到新錄音目錄。選取包含 `sessions` 的上層目錄，從系統匣完全結束程式後重新開啟。確認舊錄音可以回放，再刪除原檔。自訂位置使用絕對路徑，請一併備份外部目錄、`portable.toml` 和 `storage-folders.toml`（若有）。

## 讓 AI 助理讀取單場會議

在解壓縮後的資料夾中執行以下指令，並將 `<ID>` 換成會議識別碼。

```powershell
.\SonaLeaf-CLI.exe --json doctor
.\SonaLeaf-CLI.exe mcp-config --meeting <ID>
```

第二個指令會輸出唯讀的 stdio MCP 設定。將該項目加入可信任用戶端的 `mcpServers`。**省略 `--meeting` 會開放整個未鎖定的資料庫。** 遠端助理可能將讀取到的內容傳送給模型供應商。

## 在 Windows 上建置

請準備 PowerShell 7、Rust stable MSVC、Visual Studio C++ 建置工具、Windows SDK、x64 CRT、CMake 與 libclang。必要時將 `LIBCLANG_PATH` 指向 `libclang.dll` 所在的目錄。第一次建置需要連線下載相依套件。

```powershell
./Build-SonaLeaf.ps1 -CheckSpace
./Build-SonaLeaf.ps1
./Package-SonaLeaf.ps1 -Name SonaLeaf
./Start-SonaLeaf.cmd
```

啟動指令會開啟已建置的 `LocalBuild/SonaLeaf/SonaLeaf.exe`。復原與診斷細節請參閱[簡體中文操作指南](SonaLeaf.md)。

## 授權與致謝

聲頁以 Anarlog 社群版原始碼為基礎獨立維護，未包含企業版目錄。詳見 [MIT 授權](LICENSE) 與[原始專案及第三方授權聲明](LICENSING.md)。

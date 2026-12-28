<p align="center"><img src="apps/desktop/assets/studio/app.png" width="76" alt="SonaLeaf"></p>
<h1 align="center">SonaLeaf · 聲頁</h1>
<p align="center"><a href="README.md">English</a> · <a href="README.zh-TW.md">繁體中文</a></p>

Record a meeting on Windows, check both sides of the conversation, and keep the audio, transcript and notes together. Recording and playback work without an account or an AI model.

**[Download 1.0.0 for Windows x64](https://github.com/MostimaJK/SonaLeaf/releases/download/v1.0.0/SonaLeaf-1.0.0-windows-x64.zip)** · [SHA-256](https://github.com/MostimaJK/SonaLeaf/releases/download/v1.0.0/SHA256SUMS.txt) · [Release notes](https://github.com/MostimaJK/SonaLeaf/releases/tag/v1.0.0)

![SonaLeaf recording desk with separate computer audio and microphone controls](docs/screenshots/desk.png)

## Record your first meeting

1. Extract the full ZIP to a writable folder on a non-system drive such as `D:\SonaLeaf`. Keep the DLLs beside **SonaLeaf.exe** and double-click it.
2. Open your meeting app and keep its window visible. SonaLeaf can suggest a meeting app automatically. Check the source before you start.
3. Choose one application to isolate its process tree. A browser may include several tabs. **All computer audio** also captures notifications and other apps. For a voice memo, choose microphone only.
4. With everyone's permission, run the eight-second sound check while someone speaks. Check each enabled input for activity. The check saves no audio.
5. Start recording manually. The live view shows the last eight seconds of computer and microphone levels. Stop and play back a short sample before relying on a new setup.

To work with an existing file, select **Import audio** and drop one file, such as an MP3 or WAV, into the recording library.

## From audio to notes

Transcription and summarization have separate settings. Download a multilingual Whisper model for local transcription after recording, or configure your own speech provider. For summaries, connect a local service such as Ollama or supply a compatible API. The ZIP includes no speech or language models or API credentials. External services receive the audio or text you send for processing.

![Meeting reminders, transcription and summary settings](docs/screenshots/settings.png)

*Screenshots show the Simplified Chinese interface in version 1.0.0.*

## Keep your files together

| Contents | Default location beside the executable |
| --- | --- |
| Library, notes and summaries | `Data/library.sqlite` |
| Recordings and recovery files | `Data/Recordings/sessions/` |
| Local models and download cache | `Models/` and `Downloads/` |
| Exported files | `Exports/` |

In **Settings → Privacy and data**, choose storage folders. To move recordings, stop recording, back up your files and copy the entire `sessions` folder into the new recording directory first. Select its parent directory, quit from the tray and reopen SonaLeaf. Check playback before deleting the original. Custom paths are absolute. Back up `portable.toml`, `storage-folders.toml` if present, and any external folders along with your data.

## Give an agent access to one meeting

Run these commands from the extracted folder. Replace `<ID>` with a meeting ID.

```powershell
.\SonaLeaf-CLI.exe --json doctor
.\SonaLeaf-CLI.exe mcp-config --meeting <ID>
```

The second command prints a read-only stdio MCP configuration. Merge the entry into a trusted client's `mcpServers`. **Omitting `--meeting` grants access to the whole unlocked library.** A remote agent may send the content it reads to a model provider.

## Build on Windows

Use PowerShell 7, Rust stable MSVC, Visual Studio C++ Build Tools with the Windows SDK and x64 CRT, CMake and libclang. Set `LIBCLANG_PATH` to the directory containing `libclang.dll` if needed. The first build downloads dependencies.

```powershell
./Build-SonaLeaf.ps1 -CheckSpace
./Build-SonaLeaf.ps1
./Package-SonaLeaf.ps1 -Name SonaLeaf
./Start-SonaLeaf.cmd
```

The launcher opens the existing build at `LocalBuild/SonaLeaf/SonaLeaf.exe`. See the [detailed guide in Simplified Chinese](SonaLeaf.md) for recovery and diagnostics.

## License and credits

SonaLeaf is independently maintained and based on the Anarlog community code. The enterprise directory is excluded. See the [MIT license](LICENSE) and [upstream and third-party notices](LICENSING.md).

<p align="center"><img src="design/logo-1024.png" width="128" alt="Daemon icon"></p>

# Daemon

A **Windows**, **Linux** and **Android** app (Rust + Tauri v2) that uses **Google Colab** GPUs with your own account
to run AI models in the cloud, or talks to API providers when you have no GPU running.

**[Download the latest version](https://github.com/SickoZack/colab-ai-server/releases/latest)**: installer for Windows,
APK for Android, `.deb` and program for Linux.

- **Chat (LLM)** with llama.cpp: GGUF models from Hugging Face, with context size and quantization picked automatically for the GPU;
- **Other engines** for big mixture-of-experts models, chosen per model: [FreeToken](https://github.com/FlashML-org/FreeToken) (Apache-2.0) and [Strata](https://github.com/Niko1221/Strata) (MIT). They are downloaded from their authors onto the Colab machine at the first start; if one does not start, llama.cpp takes over;
- **Several chats at once**, as many as the loaded model can serve at the same time (2 on a T4, 3 on an L4, 4 on the bigger GPUs and with API models): the others wait in line and start by themselves. You can read one chat while the others work, and each has its own Stop, permissions, commands and undo;
- **Long conversations**: when the context fills up, the model writes a structured memory with the whole conversation in front of it and goes on from there. Nothing is deleted: the original messages stay in the chat, the pieces that match a new question are given back to the model, and it can search the rest;
- **API models** from OpenRouter, Google AI Studio (Gemini), DeepSeek, Groq, Mistral, OpenAI or any OpenAI-compatible server; the reasoning level you pick is sent in the format each provider expects;
- **Agent, web search and Deep Research** in the chat: search one or several sources at once (academic, coding, social, news), with permissions from read-only to full;
- **Images and video** with ComfyUI, using the models you add from Hugging Face or CivitAI (Flux, SDXL, Qwen-Image, Wan, LTX and more);
- **GPU choice**: the strongest free GPU among the ones you accept, or a live search in which you decide about each GPU as it arrives;
- **LoRAs** detected automatically and offered only with compatible models;
- connection to the GPU through **Cloudflare** (default) or **Tailscale** (private network, optional);
- chats, preferences, models and LoRAs **synced** across your devices through your Google Drive;
- interface in **English, Italian, Spanish, Russian, Chinese and Japanese** (Settings → Language); the chat answers in the chosen language.

## Look and feel

- Light and dark themes made of rounded tiles on a soft grey canvas, with a sparing orange accent;
- the answers read across the whole column, like the common chatbots; only your messages are bubbles;
- the work done before an answer (thoughts, searches, files read) sits in one tidy timeline that folds into a single line;
- the server tile turns dark with an orange tag when the GPU is ready, and the resource bars change colour as they fill up;
- soft, tactile interface sounds, synthesised on the fly (no audio files);
- fonts are bundled with the app: Google Sans Flex for text and Silkscreen for the pixel titles (both SIL Open Font License, see `dist-ui/fonts/`).

The icon, "Ombra", is a shadow demon drawn for this app; its sources are in `design/`.

## Ideas from other projects

The way long conversations are compacted and searched takes ideas, not code, from
[pi](https://github.com/earendil-works/pi), [opencode](https://github.com/anomalyco/opencode), [deepagents](https://github.com/langchain-ai/deepagents) and
[lossless-claw](https://github.com/Martian-Engineering/lossless-claw), all under the MIT licence.

## Building

You need Rust, Node.js and (for Android) the Android SDK + NDK 27 and Java 17.

```bash
npm install
npx tauri build --bundles deb                     # Linux
npx tauri android build --apk --target aarch64    # Android
npx tauri build --bundles nsis                    # Windows (on a Windows PC, with the MSVC build tools)
```

The Windows installer is also built and tested on a real Windows machine by the `Windows` workflow
(`.github/workflows/windows.yml`). It is not signed, so SmartScreen may ask for a confirmation the first time
("More info" → "Run anyway"). On Windows the agent runs PowerShell commands, and DeepSeek Harness is not available.

`build-all.sh` does Linux and Android, bumps the version and copies the packages to `~/Documents/Colab AI Server`
(or to the folder set in `OUT_DIR`). After the push, `windows-exe.sh` waits for the Windows build and puts its
installer there too, then `github-release.sh` publishes them all on the downloads page.

The app keeps its internal identifier (`com.colabaiserver.rust`) and binary name (`colab-ai-server`), so
updating from an older version keeps your chats and settings.

## Layout

| Folder | Contents |
|---|---|
| `src-tauri/src` | Rust app (Colab account, GPUs, chat, sync, models, API providers) |
| `src-tauri/scripts` | Python scripts run on the Colab GPU (llama.cpp, ComfyUI, tunnel) |
| `dist-ui` | user interface (HTML/JS/CSS, theme, fonts) |
| `design` | app icon sources |
| `src-tauri/examples/live_probe.rs` | command-line test tool |

# Colab AI Server

A **Linux** and **Android** app (Rust + Tauri v2) that uses **Google Colab** GPUs with your own account
to run AI models in the cloud:

- **Chat (LLM)** with llama.cpp: GGUF models from Hugging Face, with context size and quantization picked automatically for the GPU;
- **Images and video** with ComfyUI, using the models you add from Hugging Face or CivitAI (Flux, SDXL, Qwen-Image, Wan, LTX and more);
- **LoRAs** detected automatically and offered only with compatible models;
- connection to the GPU through **Cloudflare** (default) or **Tailscale** (private network, optional);
- chats, preferences, models and LoRAs **synced** across your devices through your Google Drive;
- interface in **English, Italian, Spanish, Russian, Chinese and Japanese** (Settings → Language); the chat answers in the chosen language.

## Building

You need Rust, Node.js and (for Android) the Android SDK + NDK 27 and Java 17.

```bash
npm install
npx tauri build --bundles deb                     # Linux
npx tauri android build --apk --target aarch64    # Android
```

`build-all.sh` does both, bumps the version and copies the packages to `~/Documents/Colab AI Server`
(or to the folder set in `OUT_DIR`).

## Layout

| Folder | Contents |
|---|---|
| `src-tauri/src` | Rust app (Colab account, GPUs, chat, sync, models) |
| `src-tauri/scripts` | Python scripts run on the Colab GPU (llama.cpp, ComfyUI, tunnel) |
| `dist-ui` | user interface (HTML/JS/CSS) |
| `src-tauri/examples/live_probe.rs` | command-line test tool |

# Colab AI Server

App per **Linux** e **Android** (Rust + Tauri v2) che usa le GPU di **Google Colab** con il tuo account
per far girare modelli in locale sul cloud:

- **Chat (LLM)** con llama.cpp: modelli GGUF da Hugging Face, contesto e quantizzazione scelti in automatico per la GPU;
- **Immagini e video** con ComfyUI, con i modelli che aggiungi tu da Hugging Face o CivitAI (Flux, SDXL, Qwen-Image, Wan, LTX e altri);
- **LoRA** riconosciuti in automatico e proposti solo con i modelli compatibili;
- collegamento alla GPU via **Cloudflare** (predefinito) o **Tailscale** (rete privata, opzionale);
- chat, preferenze, modelli e LoRA **sincronizzati** tra i tuoi dispositivi tramite il tuo Google Drive.

## Compilare

Servono Rust, Node.js e (per Android) Android SDK + NDK 27 e Java 17.

```bash
npm install
npx tauri build --bundles deb                     # Linux
npx tauri android build --apk --target aarch64    # Android
```

`build-all.sh` fa entrambe le cose, alza la versione e copia i pacchetti in `~/Documents/Colab AI Server`
(o nella cartella indicata da `OUT_DIR`).

## Struttura

| Cartella | Contenuto |
|---|---|
| `src-tauri/src` | app in Rust (account Colab, GPU, chat, sincronizzazione, modelli) |
| `src-tauri/scripts` | script Python eseguiti sulla GPU Colab (llama.cpp, ComfyUI, tunnel) |
| `dist-ui` | interfaccia (HTML/JS/CSS) |
| `src-tauri/examples/live_probe.rs` | strumento di prova da riga di comando |

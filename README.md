<p align="center"><img src="design/logo-1024.png" width="128" alt="Daemon icon"></p>

# Daemon

**An AI chat and an agent that does things, on Windows, Linux and Android.** The models run on the GPUs of
**Google Colab** with your own account, or at an API provider when you have no GPU running. Chats, settings, memory and
pictures are the same on all your devices: start on the computer, go on from the phone.

**[Download the latest version](https://github.com/SickoZack/colab-ai-server/releases/latest)**: installer for Windows,
APK for Android, `.deb` and program for Linux.

<p align="center"><img src="design/screens/several-chats.webp" width="820" alt="The desktop app: the agent has read two files, run a script and written a summary, while two other chats go on"></p>

<table>
<tr>
<td width="33%" valign="top"><img src="design/screens/agent.webp" alt="The steps of the agent in the chat"><br><b>An agent that works</b><br>It reads your files, writes the result, runs commands on the computer. Every step is there to open.</td>
<td width="33%" valign="top"><img src="design/screens/question.webp" alt="A question of the agent with answers to tap"><br><b>It asks when it matters</b><br>Tap an answer, write your own, or let it decide. On Android from the notification too.</td>
<td width="33%" valign="top"><img src="design/screens/gpu.webp" alt="The live search of a Colab GPU"><br><b>Your GPU from Colab</b><br>See what is free, how often, and what it costs. You decide as each one arrives.</td>
</tr>
<tr>
<td valign="top"><img src="design/screens/memory.webp" alt="The settings of a model with the memory bar"><br><b>Memory under control</b><br>The bar fills while you change context, version and engine, so you know what fits.</td>
<td valign="top"><img src="design/screens/images.webp" alt="The form to create pictures"><br><b>Pictures and videos</b><br>Create them from a text or from an image, with the settings each model really has.</td>
<td valign="top"><img src="design/screens/models.webp" alt="The search of models on Hugging Face"><br><b>Models from Hugging Face</b><br>Search, add, and see at once on which GPUs each one runs.</td>
</tr>
</table>

<sub>The screens show the app with example data.</sub>

## The agent, on the computer and on the phone

Say what you want done. The agent looks at what is there, works step by step with its tools, checks the result and tells
you what it did. On **Android** it is the same agent, not a reduced one: it works in a folder of the phone, uses a real
browser and can ask you things from a notification. The one thing Android does not allow is running commands.

| What it can do | Windows and Linux | Android |
|---|:-:|:-:|
| Read files: code, Word, Excel, PowerPoint, PDF, ZIP, pictures | yes | yes |
| Create and edit files, real Word documents too, in the folder you choose | yes | yes, also a folder of the phone |
| Find files by name and search inside them | yes | yes |
| Use a browser like a person: open, click, type, scroll, drag, fill in forms, download, save the pictures of a page | yes | yes |
| Search the web and read the pages, with numbered sources | yes | yes |
| Run commands and programs (PowerShell or bash), leave them in the background and follow them | yes | no |
| Try a web page it has just made and read its errors | yes | yes |
| Make pictures and videos while it works | yes | yes |
| Use your skills and your plugins (MCP) | web plugins and local programs | web plugins |
| Remember what you tell it to, in every chat and on every device | yes | yes |
| Ask you a question with answers to tap, or a permission | in the chat | in the chat and from the notification |
| Work on what you share from another app | drag and drop | Share → Daemon |

Some things to ask it:

- *"Sort the invoices in this folder by month and make a table with the totals."*
- *"The tests fail: find out why and fix it."*
- *"Compare these three phones on the shops' sites and tell me which one to buy, with the links."*
- *"Make a page to split the bill at the restaurant, and try it."*
- *"Read this contract and write in a Word file the points I should have changed."*

**You decide how far it can go**, with four levels: *Plan* (it only looks and proposes), *Ask* (it asks before every change),
*Auto* (it works in its folder and asks for what is risky), *Full*. Changes to files can be undone, and Stop ends
everything it started.

**It is made for open models**, also small and very compressed ones. The instructions are short, so little of the context
goes to them. Every mistake comes back to the model in a form it can use: a call with a wrong name is understood, a broken
one is explained, a syntax error in a file is shown at once, a file you named that is missing at the end is noticed. On a
slow GPU the model acts early instead of planning everything in its head; at the highest reasoning level it keeps all its
thoughts from one step to the next. An answer cut by the length limit goes on by itself, a long job can take hundreds of
steps, and the `AGENTS.md` of a project is followed.

## The chat

<p align="center"><img src="design/screens/answer.webp" width="820" alt="An answer with a table, a formula and coloured code, in the dark theme"></p>

- **Several chats at once**, as many as the loaded model can serve (2 on a T4, 3 on an L4, 4 on the bigger GPUs and with API models). The others wait in line; each has its own Stop, permissions, commands and undo.
- **Answers easy to read**: formulas, tables, code with its colours, live previews of web pages, interactive explanations.
- **Search in all the chats**, folders, pinned chats, a draft kept for each one, versions of an answer, editing and going back to an earlier message.
- **Web search and Deep Research** with one or several sources (academic, coding, social, news): a plan, more researchers in parallel, a report with citations.
- **Long conversations**: when the context fills up, the model writes a structured memory with the whole conversation in front of it and goes on from there. Nothing is deleted: the original messages stay in the chat, and the model can search them.
- **Attachments**: documents, spreadsheets, PDF, archives, pictures.

## The same on every device

Through a private file in your Google Drive: chats, folders, chat settings, the memory of the agent, skills, plugins, your models with
their settings, LoRAs, API providers, and the gallery of pictures and videos.

## Models and GPUs

- **Language models** with llama.cpp: any GGUF model from Hugging Face, with context size and quantization picked for the GPU by themselves.
- **Other engines** for big mixture-of-experts models, chosen per model: [FreeToken](https://github.com/FlashML-org/FreeToken) (Apache-2.0) and [Strata](https://github.com/Niko1221/Strata) (MIT). They are downloaded from their authors onto the Colab machine at the first start; if one does not start, llama.cpp takes over.
- **API models** from OpenRouter, Google AI Studio (Gemini), DeepSeek, Groq, Mistral, OpenAI or any OpenAI-compatible server, each with the reasoning levels it really has.
- **Images and video** with ComfyUI, using the models you add from Hugging Face or CivitAI (Flux, SDXL, Qwen-Image, Wan, LTX and more). LoRAs are recognised and offered only with the models they fit.
- **GPU choice**: the strongest free GPU among the ones you accept, or a live search in which you decide about each GPU as it arrives.
- The connection to the GPU goes through **Cloudflare** (default) or **Tailscale** (private network, optional).

The interface is in **English, Italian, Spanish, Russian, Chinese and Japanese** (Settings → Language); the chat answers in the
chosen language.

## Look and feel

- Light and dark themes made of rounded tiles on a soft grey canvas, with a sparing orange accent;
- the answers read across the whole column, like the common chatbots; only your messages are bubbles;
- the work done before an answer (thoughts, searches, files read) sits in one tidy timeline that folds into a single line;
- the server tile turns dark with an orange tag when the GPU is ready, and the resource bars change colour as they fill up;
- soft, tactile interface sounds, synthesised on the fly (no audio files);
- fonts are bundled with the app: Google Sans Flex for text and Silkscreen for the pixel titles (both SIL Open Font License, see `dist-ui/fonts/`).

The icon, "Ombra", is a shadow demon drawn for this app; its sources are in `design/`.

## Ideas from other projects

They are ideas, not code, from projects under the MIT licence. For the agent (short instructions, repair of wrong calls,
check of the syntax): [pi](https://github.com/earendil-works/pi), [opencode](https://github.com/anomalyco/opencode) and
[SWE-agent](https://github.com/SWE-agent/SWE-agent). For the way long conversations are compacted and searched: pi, opencode,
[deepagents](https://github.com/langchain-ai/deepagents) and [lossless-claw](https://github.com/Martian-Engineering/lossless-claw).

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
| `design` | app icon sources, screens of this page |
| `src-tauri/examples/live_probe.rs` | command-line test tool |
| `tests` | the scripts tried without a GPU, the whole app tried on a virtual screen (`tests/app`), the exam of the agent with a real model (`tests/exam`) |

<p align="center"><img src="design/logo-1024.png" width="128" alt="Prometio icon"></p>

# Prometio

> **One clean, beautifully designed native app for all your AI — on Linux, Windows, and Android.**
> Run open models on your **Google Colab GPUs** or connect any **API provider / local server** without juggling notebooks, scripts, or half a dozen different apps.

**Prometio** simplifies everything into a single fast, lightweight Rust/Tauri workspace: LLM chat with web search & Deep Research, a sandboxed AI agent with an embedded browser, an Image & Video Studio, a 24/7 personal bot with synced memory and Android notifications, and a voice to talk with it, made on your own device. Open-source (GNU GPL v3.0), private, and zero telemetry — just bring your own Colab account or API keys.

**[Download the beta](https://github.com/SickoZack/prometio/releases/latest)**: installer for Windows,
APK for Android, `.deb` and standalone binary for Linux.

| | Prometio |
|---|---|
| **Platforms** | Linux, Windows, and Android — one consistent, fluid native interface |
| **Models & GPUs** | Google Colab GPUs (`llama.cpp`, FreeToken, Strata, ComfyUI, Diffusers), any OpenAI-compatible API, or local servers |
| **Autonomous Agent** | Sandboxed shell & files, built-in browser, app preview, MCP plugins, skills, Deep Research, and file rewind |
| **Personal Bot** | Clean conversational thread, background tasks, reminders, cross-device memory & Android notifications |
| **Voice** | Talk with the agent and interrupt it, or dictate: ten languages to download, understood on your device (Telegram TinyASR, ~34 MB per language pack) |
| **Privacy & License** | GNU GPL v3.0 — open-source, zero telemetry, private Google Drive sync |

<p align="center"><img src="design/screens/several-chats.webp" width="820" alt="The desktop app: the agent has read two files, run a script and written a summary, while two other chats go on"></p>

<table>
<tr>
<td width="33%" valign="top"><img src="design/screens/pages.webp" alt="A finger moves the pages from the chat to the bot and to the models: the mascot jumps away over the side of the screen and comes back in, then the dark theme spreads from its button"><br><b>Alive under your finger</b><br>The pages follow your hand, the mascot jumps from one to the next, the dark theme spreads from its button.</td>
<td width="33%" valign="top"><img src="design/screens/picture-in-chat.webp" alt="An answer with the picture the agent has just made: a fox with a yellow scarf in the snow"><br><b>What it makes is in the answer</b><br>Pictures and videos made by the agent are there in the chat, big and always in view.</td>
<td width="33%" valign="top"><img src="design/screens/viewer.webp" alt="A picture opened on the whole screen, with the buttons Copy, Save, To chat and Delete"><br><b>Look closer</b><br>Two fingers or the wheel to zoom, a swipe for the next one, down to put it away.</td>
</tr>
<tr>
<td valign="top"><img src="design/screens/bot.webp" alt="The chat with the bot on the phone: the news of the morning, a reminder asked and its card"><br><b>A bot that is always there</b> (beta)<br>Write to it like to a person, from any device. It remembers, reminds you, and works with the app closed.</td>
<td valign="top"><img src="design/screens/bot-home.webp" alt="Where the bot lives: this phone, a computer or a server, and the model it thinks with"><br><b>It lives where you want</b><br>On the phone, on a computer or on a small server of yours. The other devices talk to it.</td>
<td valign="top"><img src="design/screens/agent.webp" alt="The steps of the agent in the chat"><br><b>An agent that works</b><br>It reads your files, writes the result, runs commands on the computer. Every step is there to open.</td>
</tr>
<tr>
<td valign="top"><img src="design/screens/question.webp" alt="A question of the agent with answers to tap"><br><b>It asks when it matters</b><br>Tap an answer, write your own, or let it decide. On Android from the notification too.</td>
<td valign="top"><img src="design/screens/gpu.webp" alt="The live search of a Colab GPU"><br><b>Your GPU from Colab</b><br>See what is free, how often, and what it costs. You decide as each one arrives.</td>
<td valign="top"><img src="design/screens/memory.webp" alt="The settings of a model in the expert view: the memory bar, the engine, the version, the context"><br><b>Simple, or everything</b><br>Four choices and it is ready, or the expert view with every control. The bar fills while you change, so you know what fits.</td>
</tr>
<tr>
<td valign="top"><img src="design/screens/images.webp" alt="Two photos and what to do with them"><br><b>Pictures and videos</b><br>On your GPU or with a key, at any provider. Create, edit your photos with words, go on with a video: with what each model can really do.</td>
<td valign="top"><img src="design/screens/models.webp" alt="The search of models on Hugging Face"><br><b>Models from Hugging Face</b><br>Search, add, and see at once on which GPUs each one runs.</td>
<td valign="top"><img src="design/screens/phone-chat.webp" alt="The same chat in the light theme, with the work going on in two more chats"><br><b>Light or dark</b><br>The same app on every device, with your chats, tasks and settings already there.</td>
</tr>
</table>

<sub>The screens show the app with example data.</sub>

## The agent, on the computer and on the phone

Say what you want done. The agent looks at what is there, works step by step with its tools, checks the result and tells
you what it did. On **Android** it is the same agent, not a reduced one: it works in a folder of the phone, uses a real
browser and can ask you things from a notification. The one thing Android does not allow is running commands: there the bot can use a small Linux machine of Colab instead.

| What it can do | Windows and Linux | Android |
|---|:-:|:-:|
| Read files: code, Word, Excel, PowerPoint, PDF, ZIP, pictures | yes | yes |
| Create and edit files, real Word documents too, in the folder you choose | yes | yes, also a folder of the phone |
| Find files by name and search inside them | yes | yes |
| Use a browser like a person: open, click, type, scroll, drag, fill in forms, download, save the pictures of a page | yes | yes |
| Share that browser with you: type an address, go back and forward, and ask about the page you are looking at | yes | yes |
| Search the web and read the pages, with numbered sources | yes | yes |
| Run commands and programs (PowerShell or bash), leave them in the background and follow them | yes | only the bot, on a small Linux machine of Colab |
| Try the site or the app it has just made: press the buttons, fill in the forms, look at it as on a phone and on a computer, read the errors, repair | yes | yes |
| Open the program with a window it has just made (a game, a desktop app) on a screen of its own, look at it and use it, while you watch and your screen is left alone | Linux | |
| Make pictures and videos while it works | yes | yes |
| Use your skills and your plugins (MCP) | web plugins and local programs | web plugins |
| Remember what you tell it to, in every chat and on every device | yes | yes |
| Ask you a question with answers to tap, or a permission | in the chat | in the chat and from the notification |
| Work on what you share from another app | drag and drop | Share → Prometio |
| Talk with it aloud, or dictate a message: the microphone is understood on the device | yes | yes |

Some things to ask it:

- *"Sort the invoices in this folder by month and make a table with the totals."*
- *"The tests fail: find out why and fix it."*
- *"Compare these three phones on the shops' sites and tell me which one to buy, with the links."*
- *"Make a page to split the bill at the restaurant, and try it."*
- *"Read this contract and write in a Word file the points I should have changed."*

**You decide how far it can go**, with four levels: *Plan* (it only looks and proposes), *Ask* (it asks before every change),
*Auto* (it works in its folder and asks for what is risky), *Full*. Stop ends everything it started.

**It is kept away from the rest of your computer.** On Linux, in *Auto*, the programs the agent starts live in a room of their
own, like a container, made by the system itself with nothing to install:

- they write only in the work folder, and do not see your keys, passwords, browser, documents, open terminals or the temporary
  files of other programs;
- they connect only to the servers they have started, to the sites of packages and code, and to the ones the command names. For
  any other site the agent asks; the other programs on your computer and the devices of your house are never reached in silence;
- the agent reads and writes files behind the same walls, so a link hidden in a project leads nowhere;
- what git would run later, outside of the room, is taken away after every command.

On every system it asks before paying, sending, publishing, deleting, typing a password or opening a device of your network, and
before making a video that is paid with your key: it says with which model, and what it costs. The
question shows the whole command, hidden characters included. When a page or a file tries to give it orders it does not follow
them, tells you, and from then on asks before every action. The instructions of a folder (`AGENTS.md`) are followed only after
you have read them and said yes. On Windows there is no such room: there the rules and the questions do the work, and the agent
asks before it runs a program of a project. Give the agent a folder of its own.

**You can go back.** *Rewind*, under each of your messages, takes the chat back to that point and, if you want, the files too:
what the agent has changed, renamed, deleted or created, with its tools, its commands or its helpers. *Delete* takes away a
message with everything below it, and *Edit* starts again from it: both ask whether the files go back as well.

**A team of models.** One model leads: it splits the work, hands it out, checks what comes back and has the mistakes repaired.
Up to four others do the work with the same tools. Each of them can be the model on your GPU, a second Colab session (when
Colab gives you one) or an API model: a big one that thinks and quick ones that write, for example. When one does not answer,
its work goes to another. They write in separate copies of the folder, so nobody writes over the work of another: at the end the
changes come together file by file, and where two disagree the one that leads is told.

**A goal, and it does not stop before.** `/goal` and what must be true at the end: when the agent thinks it has finished it is
asked to prove it, and goes on until the goal is reached or it can say what is in the way.

**It is made for open models**, also small and very compressed ones. The instructions are short, so little of the context
goes to them. Every mistake comes back to the model in a form it can use: a call with a wrong name is understood, a broken
one is explained, a syntax error in a file is shown at once, a file you named that is missing at the end is noticed. On a
slow GPU the model acts early instead of planning everything in its head; at the highest reasoning level it keeps all its
thoughts from one step to the next. An answer cut by the length limit goes on by itself, a long job can take hundreds of
steps, and the `AGENTS.md` of a project is followed.

## The bot (beta)

<p align="center"><img src="design/screens/bot-desktop.webp" width="820" alt="The chat with the bot on the computer: a job that has just been done, a reminder with its card, the pages Chat and Tasks"></p>

An assistant you write to like to a person. It is one, the same on all your devices; it has a folder of its own, every tool of
the agent, a memory, and it works by itself.

- **One clean chat that never ends.** Write from the phone or from the computer: the chat, the tasks and what it knows about you are the same everywhere. No raw chain-of-thought or noisy developer logs in the bot thread — just a calm status while it works, approval cards when confirmation is needed, and clean answers.
- **It lives where you want**: on the phone, on a computer that stays on, or on [a small server without a screen](#the-bot-on-a-server-of-yours). There it does its jobs and answers what you write from every other device. If its home is off, the phone takes over by itself.
- **Reminders and jobs**, just by asking: *"remind me in 40 minutes to water the plants"*, *"every morning at eight tell me the news"*, *"keep an eye on the price of this"*. Each one gets a card in the chat, to change it or pause it with a tap. Reminders need neither a model nor the network, and ring on all your devices.
- **It writes first when it has a good reason.** Some times a day it goes over what you told it, its tasks and the list you gave it, and stays silent if there is nothing useful to say. You choose how often, or never; at night it makes no sound.
- **It asks for your yes** for what goes beyond its folder (writing elsewhere, reading keys, paying, sending): in the chat, and on the phone with a notification and two buttons, wherever it is working. No answer means no. What you allow it remembers, and you can take it back.
- **It remembers.** The oldest part of the chat becomes a short memory, so nothing is forgotten and little is spent. What matters about you goes among the memories of the app, that you can read, correct and delete.
- **On Android it works with the app closed**: the alarm of the system wakes it at the right minute, it does its work (browser included), sends a notification and goes back to sleep. You can answer from the notification, or put a reminder off by ten minutes. On the computer it goes on when you close the window, from the icon near the clock, and it can start with the computer.
- **You choose what it thinks with**: an API model, always ready, or your own model on Colab while it is on. No GPU is ever switched on by the bot.
- **Programs from the phone**, if you allow it: for a chart, a PDF or a video it switches on a small Linux machine of Colab, without a GPU, uses it and switches it off. It is ready in about ten seconds and sees only the folder of the bot.

Your devices talk to each other through private files in your own Google Drive: no port is opened, and it works from any network.

### The bot on a server of yours

Any Linux computer that stays on will do (x86-64, for example a mini PC or a small virtual machine). Install the `.deb` and start the same
program without its window:

```bash
sudo apt install ./prometio-beta-*-linux.deb
colab-ai-server --server            # the first time it gives you a link to sign in with Google, and asks for the code
colab-ai-server --server --install  # from then on it starts with the computer, as a systemd service of your user
```

The bot moves there with your models, tasks and memories, and the server appears in the app among the places where it can live.

**When the credit runs out.** Choose a *backup model* and the chat, or the bot, goes on with it from the same point, and says so. Without
one you are told in plain words which service has stopped and why; nothing is spent elsewhere without your choice.

## The chat

<p align="center"><img src="design/screens/answer.webp" width="820" alt="An answer with a table, a formula and coloured code, in the dark theme"></p>

- **Several chats at once**, as many as the loaded model can serve (2 on a T4, 3 on an L4, 4 on the bigger GPUs and with API models). The others wait in line; each has its own Stop, permissions, commands and undo.
- **Answers easy to read**: formulas, tables, code with its colours, live previews of web pages, interactive explanations.
- **The thoughts of the model as they come**, API models included, folded away when the answer starts.
- **The real speed**: the tokens per second are the ones the server has counted, or weighed from the text when it does not say; the total is of the whole answer, with every step of the agent.
- **Search in all the chats**, folders, pinned chats, a draft kept for each one, versions of an answer, editing and going back to an earlier message.
- **Web search and Deep Research** with one or several sources (academic, coding, social, news). The plan comes from the whole conversation, so *"look into it"* is enough, typos included: as few searches as the question needs, up to three researchers at work together, a report with citations. When it is not clear what to look for, it asks.
- **Long conversations**: when the context fills up, the model writes a structured memory with the whole conversation in front of it and goes on from there. Nothing is deleted: the original messages stay in the chat, and the model can search them.
- **Offline voice dictation (TinyASR)**: tap the microphone in Chat or Bot to dictate with streaming live text and punctuated second-pass accuracy — powered by [tinyasr](https://github.com/dkaraush/tinyasr) (Apache-2.0) and [TelegramMessenger/TinyASR](https://huggingface.co/TelegramMessenger/TinyASR) (~34 MB per language pack). Audio never leaves your device.
- **Talk with the agent**: with nothing written, the button on the right opens a conversation. It listens, answers aloud while it writes, and stops when you speak over it. What you say is understood on your device; the voice is the one of the system or, on Linux, [Piper](https://github.com/rhasspy/piper), downloaded once. A permission is never given by voice: for that there is the screen.
- **The languages of the voice** are downloaded and taken away one by one in Settings → Chat: English, Italian, Spanish, French, German, Portuguese, Russian, Ukrainian, Chinese and Japanese (on Linux Japanese is for dictation only).
- **Commands**: type `/` to see them all, each with what it does. A command takes its colour while you write, so you know it is not read as text.
- **Attachments**: documents, spreadsheets, PDF, archives, pictures.

<p align="center"><img src="design/screens/commands.webp" width="820" alt="The list of the commands of the chat, each with what it does"></p>

## The same on every device

Everything stays in one private folder of your Google Drive (the app sees only the files it has made): chats, folders, chat settings, the tasks of the bot, the memory of the agent, skills, plugins, your models with
their settings, LoRAs, API providers, and the gallery of pictures and videos.

**A chat at work on another device is there live.** Start something on the computer, open the same chat on the phone and see
every step as it happens: answer the agent's questions, give a permission, add something, or stop it from there. With the app closed a
notification on the phone brings you the question, with the buttons to answer. No port is opened on the computer.

## Models and GPUs

<p align="center"><img src="design/screens/server.webp" width="820" alt="The page of the server on the computer: the server is running, with the memory, the GPU and the disk, the model, the GPU and one button to shut it down"></p>

**One page, one button.** Choose the model, press Start: the page says in plain words what is going on, then shows the memory, the GPU and
the disk of the machine. Everything else (which GPUs you accept, the private network, when it turns itself off, the full log) is one tap away.

- **Language models** with llama.cpp: any GGUF model from Hugging Face, with context size and quantization picked for the GPU by themselves. There is no list of models to bring up to date: Prometio reads what the files say of themselves, finds the parts kept in files of their own, and brings in a newer llama.cpp when a model needs it.
- **Other engines** for big mixture-of-experts models, chosen per model: [FreeToken](https://github.com/FlashML-org/FreeToken) (Apache-2.0) and [Strata](https://github.com/Niko1221/Strata) (MIT). They are downloaded from their authors onto the Colab machine at the first start; if one does not start, llama.cpp takes over.
- **Settings for everybody**: the simple view has four choices (automatic, more context, more quality, faster) and says at once if they fit; the expert view has every number and every control.
- **API models from any provider**: see below.
- **Images and video** with ComfyUI, using the models you add from Hugging Face or CivitAI. LoRAs are recognised and offered only with the models they fit. See below.
- **Colab's official interface**: the GPU is asked for with Google's public API, so the stronger ones arrive when they are there.
- **GPU choice**: the strongest free GPU among the ones you accept, or a live search in which you decide about each GPU as it arrives.
- **Deleted models can come back**: they wait in "Deleted", on every device.
- The connection to the GPU goes through **Cloudflare** (default) or **Tailscale** (private network, optional).

### Any provider, found by the app

<p align="center"><img src="design/screens/any-provider.webp" width="820" alt="The choice of who makes the pictures: the GPU of Colab, or the models of three providers of APIs"></p>

Paste an address, even only the one of its site, and a key. Nothing is written in the app for one provider or another: it looks
by itself for

- where the service answers and how it wants the key to be shown;
- its models, how much context each one holds, at which levels it reasons and what it costs. What the provider does not say is looked for in the public
  catalogue of [models.dev](https://models.dev), then asked to the server itself; and you can always correct it by hand;
- which models make **pictures** and which make **videos**, where they are asked for and with which words: from the description
  of the API when there is one, from the guide of the provider, and at last by trying with a request that costs nothing and reading why it is
  refused. What it learns is kept, so the next request is right at once.

A key goes only to the house of its provider, and never follows a redirect out of it. A photo that a model does not accept is
never dropped in silence: nothing is made, and nothing is spent.

## Pictures and videos

Choose who makes them, one for the pictures and one for the videos: the GPU of Colab, or a model of any provider you have a key
for. The page shows only the shapes, the sizes, the lengths and the options that model has, with the price where it is known and
the real cost at the end. A video keeps being made if you close the app, and it is there when you open it again.

<p align="center"><img src="design/screens/edit-photo.webp" width="820" alt="Editing with words: the photo of a fox, the photo of a scarf, and the fox wearing that scarf"></p>

On your GPU the app knows what each family of models can do (Flux, Flux.2, Flux.3, Qwen-Image, Z-Image, Krea 2, SDXL, SD 3.5, Chroma, MiniMax H3,
LTX-2, Wan, HunyuanVideo and more) and shows only that: the sizes it makes by itself on your GPU up to its largest one, the
length, the frame rates, and only the settings that change something.

- **Create** a picture, **edit** a photo with words (*"put the scarf of photo 2 on the fox of photo 1"*, up to four photos with the models made for it), **retouch** the part you paint over (the rest of the photo stays the original, pixel by pixel), or make a **variation**.
- **Videos** from a text or a picture, with sound where the model has it, ending on a picture of your choice, or **going on from a video** you already have. LTX-2 makes Full HD, 2K and 4K in two passes, as its authors do.
- **Models and add-ons apart**: the search of pictures and videos shows the models that work by themselves on one side, LoRAs and pieces of models on the other. Each LoRA says which model it is for, and whether you already have it.
- **LoRAs from a link**: paste the page of a LoRA on Hugging Face or CivitAI. If it has more than one you choose which; the app tells which models it is for, adds the words its author asks for, takes both halves of a Wan 2.2 pair, and with a fast one (4, 6 or 8 steps) sets the steps by itself and puts them back when you take it away.
- **Enlarge** any picture or video up to 4K and make a video **smoother**, right after making it or later from the gallery.
- **The fast versions of a model** (Turbo, Lightning, Hyper, DMD, LCM) are recognised, and each one has its own steps, guidance and sampler.

**One window to look at them**, from the chat and from the gallery: two fingers, a double touch or the wheel to zoom, a swipe for the
next one, down to put it away. From there you copy, save, share, send to the chat, or go on with an edit; how a picture was made is
one touch away.

The interface is in **English, Italian, Spanish, Russian, Chinese and Japanese** (Settings → Language); the chat answers in the
chosen language.

## Look and feel

<p align="center"><img src="design/screens/home.webp" width="820" alt="The first page of the chat on the computer, in the light theme: the mascot, a greeting in pixel letters and four things to start from"></p>

- Light and dark themes made of rounded tiles on a soft grey canvas, with a sparing orange accent. The dark one spreads from its button and goes back into it;
- **a mascot that lives in the app**, "Cornetti" (little horns). It has a seat in every page and gets there with a jump; it peeps out from behind the box while you chat, looks where you touch, is surprised when the dark comes, falls asleep if nobody moves. Touch it and it hops, or laughs;
- **the pages follow the finger** on the phone, slowly or fast, and you can change your mind half way. Each one is found again where you left it;
- **every window is born where you have touched**, and goes back there;
- **it moves as fast as your screen can show**, 60, 120, 144 or whatever it has. *Reduced* saves battery, and who has turned animations off in the system sees none;
- buttons answer to a finger in 48 dots, as Google's guidelines ask, also where they look smaller; the app opens on the chat, under the status bar and the gesture line;
- the answers read across the whole column, like the common chatbots; only your messages are bubbles;
- the work done before an answer (thoughts, searches, files read) sits in one tidy timeline that folds into a single line;
- the server tile turns dark with an orange tag when the GPU is ready, and the resource bars change colour as they fill up;
- soft, tactile interface sounds, synthesised on the fly (no audio files);
- fonts are bundled with the app: Google Sans Flex for text and Silkscreen for the pixel titles (both SIL Open Font License, see `dist-ui/fonts/`).

The mascot is also the icon: a small shadow demon drawn for this app. Its sources are in `design/`.

## On the computer, and new versions

- **An icon near the clock**, on Windows and on Linux: a click brings the window back, its menu opens Prometio or quits it completely. In Settings → Appearance you choose whether closing the window closes Prometio or leaves it at work; with a GPU on it always asks first. (GNOME needs an extension to show such icons.)
- **The app tells you when there is a new version** and, when you say so, downloads it from this page and installs it. The list of the files is signed: one that is not the original is not installed.

## Ideas from other projects

The bot has code that comes from two projects under the MIT licence, rewritten for this app:
[moltis](https://github.com/moltis-org/moltis) for the rounds in which it looks for something useful to say, and
[nanobot](https://github.com/HKUDS/nanobot) for its memory. Their licences are in
[`dist-ui/third-party.txt`](dist-ui/third-party.txt) and inside the app, in Settings → About.

The rest are ideas, not code, from projects under the MIT licence. For the agent (short instructions, repair of wrong calls,
check of the syntax): [pi](https://github.com/earendil-works/pi), [opencode](https://github.com/anomalyco/opencode) and
[SWE-agent](https://github.com/SWE-agent/SWE-agent). For the team of models:
[oh-my-opencode-slim](https://github.com/alvinunreal/oh-my-opencode-slim). For the graphs of pictures and videos: ComfyUI's
[documentation and workflows](https://github.com/Comfy-Org/workflow_templates). For the way long conversations are compacted and searched: pi, opencode,
[deepagents](https://github.com/langchain-ai/deepagents) and [lossless-claw](https://github.com/Martian-Engineering/lossless-claw).
For the jobs of the bot and the one home for all the devices: [PicoClaw](https://github.com/sipeed/picoclaw) and
[OpenClaw](https://github.com/openclaw/openclaw).

The voices for Linux are the ones of [piper-voices](https://huggingface.co/rhasspy/piper-voices), each with its own licence; the separate copies for
the team were suggested by the worktrees of pi-roam-projects (MIT).

The sizes and the prices that a provider does not publish come from the open catalogue of
[models.dev](https://github.com/anomalyco/models.dev) (MIT).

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

`build-all.sh` does Linux and Android, bumps the version (not with `KEEP=1`) and copies the packages to `~/Documents/Colab AI Server`
(or to the folder set in `OUT_DIR`). After the push, `windows-exe.sh` waits for the Windows build and puts its
installer there too, then `github-release.sh` publishes them all on the downloads page. The APK is signed with the key in the
folder of `DAEMON_KEYS`; without it, with the debug key of your computer, and it does not install over the published one.

The project was previously called Colab AI Server and Daemon: the app keeps its internal identifier (`com.colabaiserver.rust`) and binary name (`colab-ai-server`), so
updating from an older version keeps your chats, Drive sync and settings intact.

## Layout

| Folder | Contents |
|---|---|
| `src-tauri/src` | Rust app (Colab account, GPUs, chat, sync, models). `providers` finds out what an API provider has, `makers` how it makes pictures and videos |
| `src-tauri/scripts` | Python scripts run on the Colab GPU (llama.cpp, ComfyUI, tunnel) |
| `dist-ui` | user interface (HTML/JS/CSS, theme, fonts) |
| `design` | app icon sources, screens of this page |
| `src-tauri/examples/live_probe.rs` | command-line test tool |
| `tests` | the scripts tried without a GPU, the whole app tried on a virtual screen (`tests/app`), the exam of the agent with a real model (`tests/exam`) |

## License

Prometio is under the [GNU General Public License v3.0](LICENSE) (`GPL-3.0-only`): you can use, study, modify and share it, provided
any distributed derivative works are also released under the GPL-3.0 with their source code and keep the [notice](NOTICE). The names
Prometio, Daemon and Cornetti, its icon and mascot, are not part of the licence: a version of your own needs a name and a face of its own.
Earlier versions keep the licence they were published under (MIT License up to beta 1.1.17, Apache License 2.0 from beta 1.1.18 to
beta 1.1.25).

The parts that come from other projects keep their own licences, listed in [`dist-ui/third-party.txt`](dist-ui/third-party.txt).

package com.colabaiserver.rust

import android.Manifest
import android.app.Activity
import android.content.pm.PackageManager
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import android.content.ContentValues
import android.content.Intent
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.MediaStore
import android.view.View
import android.view.HapticFeedbackConstants
import android.webkit.JavascriptInterface
import android.webkit.MimeTypeMap
import android.webkit.WebView
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.core.content.FileProvider
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsAnimationCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import java.io.File
import android.annotation.SuppressLint
import android.view.Gravity
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import android.webkit.WebChromeClient
import android.webkit.WebViewClient
import androidx.activity.result.contract.ActivityResultContracts
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import android.webkit.WebSettings
import org.json.JSONObject
import org.json.JSONArray
import android.app.DownloadManager
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Base64
import android.view.InputDevice
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.MotionEvent
import android.webkit.CookieManager
import android.webkit.URLUtil
import java.io.ByteArrayOutputStream

class MainActivity : TauriActivity() {
  // "choose a file" of a page open in the browser of the agent
  private var chosen: ((Int, Intent?) -> Unit)? = null
  private val chooser = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { r -> chosen?.invoke(r.resultCode, r.data); chosen = null }
  fun chooseFile(intent: Intent, done: (Int, Intent?) -> Unit): Boolean = try {
    chosen?.invoke(Activity.RESULT_CANCELED, null)
    chosen = done
    chooser.launch(intent)
    true
  } catch (_: Exception) { chosen = null; false }

  private var browser: AgentBrowserBridge? = null

  override fun onCreate(savedInstanceState: Bundle?) {
    // the page is on the whole screen, also under the clock and under the line of the gestures: it leaves them room by itself
    // (dist-ui/bars.js), so what covers the page covers them too and nothing is cut along their edge
    val clear = SystemBarStyle.auto(Color.TRANSPARENT, Color.parseColor("#801b1b1b")) { !Looks.light(this) }
    enableEdgeToEdge(SystemBarStyle.auto(Color.TRANSPARENT, Color.TRANSPARENT) { !Looks.light(this) }, clear)
    super.onCreate(savedInstanceState)
    if (savedInstanceState == null) Falls.begin(applicationContext)
    if (Build.VERSION.SDK_INT >= 29) window.isNavigationBarContrastEnforced = false

    val root: View = findViewById(android.R.id.content)
    root.setBackgroundColor(Looks.ground(this)) // the colour it had the last time: no flash of another one while it opens
    // The keyboard. A new size of the page at every frame of its animation made the page lay out the whole chat each time, and
    // it went up in jerks. Now the size changes once: when the keyboard goes away at once, when it comes up at the end, if the
    // page can slide its message box up by itself meanwhile (dist-ui/keyboard.js).
    val barTypes = WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
    val imeType = WindowInsetsCompat.Type.ime()
    var moving = 0 // animations of the keyboard still running
    var end: WindowInsetsCompat? = null // how it will be when it has stopped
    var shown = false // what the page was told
    fun below(i: WindowInsetsCompat) = i.getInsets(imeType).bottom
    fun fit() {
      val i = end ?: return
      val bars = i.getInsets(barTypes)
      root.setPadding(bars.left, 0, bars.right, below(i))
      Page.bars(bars.top, bars.bottom, resources.displayMetrics.density)
      browser?.room(bars.top, if (below(i) > 0) 0 else bars.bottom)
      if (shown != below(i) > 0) {
        shown = !shown
        Page.run("window.__keyboardIs && window.__keyboardIs($shown)")
      }
    }
    ViewCompat.setOnApplyWindowInsetsListener(root) { _, i ->
      end = i
      if (moving == 0) fit()
      // the page already gets its room from here: a WebView that also knew of the keyboard would scroll on its own
      WindowInsetsCompat.Builder(i).setInsets(imeType, Insets.NONE).build()
    }
    ViewCompat.setWindowInsetsAnimationCallback(
      root,
      object : WindowInsetsAnimationCompat.Callback(DISPATCH_MODE_STOP) {
        private fun ofKeyboard(a: WindowInsetsAnimationCompat) = a.typeMask and imeType != 0
        override fun onPrepare(animation: WindowInsetsAnimationCompat) {
          if (ofKeyboard(animation)) moving++
        }
        override fun onStart(animation: WindowInsetsAnimationCompat, bounds: WindowInsetsAnimationCompat.BoundsCompat): WindowInsetsAnimationCompat.BoundsCompat {
          val web = Page.web?.get()
          val up = end?.let { below(it) - root.paddingBottom } ?: 0
          if (!ofKeyboard(animation) || up == 0) return bounds
          if (web == null) { fit(); return bounds }
          val curve = (0..12).joinToString(",") { t -> (animation.interpolator?.getInterpolation(t / 12f) ?: (t / 12f)).toString() }
          web.evaluateJavascript("!!(window.__keyboard && window.__keyboard(${up / resources.displayMetrics.density}, ${animation.durationMillis}, [$curve], ${System.currentTimeMillis()}))") { waits ->
            if (up > 0 && waits != "true") fit()
          }
          if (up < 0) fit()
          return bounds
        }
        override fun onProgress(insets: WindowInsetsCompat, runningAnimations: MutableList<WindowInsetsAnimationCompat>) = insets
        override fun onEnd(animation: WindowInsetsAnimationCompat) {
          if (!ofKeyboard(animation)) return
          moving = maxOf(0, moving - 1)
          if (moving == 0) { fit(); Page.run("window.__keyboard && window.__keyboard(0)") }
        }
      },
    )
    ViewCompat.requestApplyInsets(root)
    preferHighRefresh()
    if (savedInstanceState == null) { ShareInbox.receive(this, intent); wantsBot(intent) }
  }

  // a notification of the bot was pressed: the page asks for it when it is ready, or is told now
  private fun wantsBot(i: Intent?) {
    val at = i?.getStringExtra("open") ?: return
    if (at != "bot" && !at.startsWith("chat:") || i.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) return
    Page.openAt = at
    Page.run("window.onOpenBot&&window.onOpenBot()")
  }

  private var page: WebView? = null

  override fun onDestroy() {
    browser?.end()
    browser = null
    // the bot knows from this that the app is closed (another window may have come meanwhile)
    if (Page.web?.get() === page) {
      Page.web = null
      VoiceRecorder.stop()
      Speaker.hush() // closed while it was speaking
    }
    super.onDestroy()
  }

  // the app is already open: something was shared with it
  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    ShareInbox.receive(this, intent)
    wantsBot(intent)
  }

  @Deprecated("Deprecated in Java")
  override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
    @Suppress("DEPRECATION")
    super.onActivityResult(requestCode, resultCode, data)
    when (requestCode) {
      PhoneFolder.ACCESS -> if (PhoneFolder.hasAccess(this)) PhoneFolder.pick(this) else PhoneFolder.done("", "Senza l'accesso ai file l'agente resta nella sua cartella.")
      PhoneFolder.PICK -> PhoneFolder.picked(this, if (resultCode == RESULT_OK) data?.data else null)
    }
  }

  override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
    super.onRequestPermissionsResult(requestCode, permissions, grantResults)
    if (requestCode == PhoneFolder.ACCESS) {
      if (PhoneFolder.hasAccess(this)) PhoneFolder.pick(this) else PhoneFolder.done("", "Senza l'accesso ai file l'agente resta nella sua cartella.")
    } else if (requestCode == VoiceRecorder.PERM_CODE) {
      val granted = grantResults.firstOrNull() == PackageManager.PERMISSION_GRANTED
      Page.run("window.onVoicePerm&&window.onVoicePerm(${if (granted) "true" else "false"})")
    }
  }

  override fun onResume() {
    super.onResume()
    preferHighRefresh() // the display may have changed (external screen, power saving turned off)
    Page.front = true
  }

  override fun onPause() {
    Page.front = false
    VoiceRecorder.stop()
    super.onPause()
  }

  private fun preferHighRefresh() = applyRefreshMode(this)

  override fun onWebViewCreate(webView: WebView) {
    Bot.open(applicationContext)
    super.onWebViewCreate(webView)
    // the page's viewport tag is followed (interface size in the Settings scales the page like a browser zoom);
    // with the default tag ("width=device-width, scale 1") nothing changes
    webView.settings.useWideViewPort = true
    webView.settings.loadWithOverviewMode = false
    webView.setBackgroundColor(Looks.ground(this))
    Page.web = java.lang.ref.WeakReference(webView)
    page = webView
    Door.giveWord(webView)
    Door.open(webView, "AndroidFileBridge", FileBridge(this))
    Door.open(webView, "AndroidPowerBridge", PowerBridge(this))
    val browser = AgentBrowserBridge(this, this, webView)
    this.browser = browser
    Door.open(webView, "AndroidAgentBrowser", browser)
    // Back closes what is in front: the agent's browser (it keeps working behind the app), then a window, a menu or the list
    // of chats of the page. Nothing is: the app goes behind and what it is doing goes on (closing it would stop an answer)
    onBackPressedDispatcher.addCallback(this, object : androidx.activity.OnBackPressedCallback(true) {
      override fun handleOnBackPressed() {
        if (browser.hideIfShown()) return
        webView.evaluateJavascript("!!(window.__back && window.__back())") { if (it != "true") moveTaskToBack(true) }
      }
    })
  }
}

/**
 * What the page sees of the three bridges below. Android shows these objects to every frame of a page, also to the closed
 * box where a page written by the model runs: each call carries a word that only the app's own page receives, before its
 * scripts (dist-ui/platform.js takes it and hides it, and gives the bridges their normal look).
 */
class Door private constructor(private val real: Any) {
  private val ways = real.javaClass.methods.filter { it.isAnnotationPresent(JavascriptInterface::class.java) }.associateBy { it.name }

  /** What can be asked, as a JSON list of names. */
  @JavascriptInterface
  fun names(word: String): String = if (word == WORD) JSONArray(ways.keys.toList()).toString() else "[]"

  /** `args` is a JSON list; the answer is in "v". */
  @JavascriptInterface
  fun call(word: String, name: String, args: String): String {
    val way = ways[name]
    if (word != WORD || way == null) return "{}"
    return try {
      val given = JSONArray(args)
      val values = way.parameterTypes.mapIndexed { i, t ->
        when (t) {
          Boolean::class.javaPrimitiveType -> given.optBoolean(i)
          Int::class.javaPrimitiveType -> given.optInt(i)
          Long::class.javaPrimitiveType -> given.optLong(i)
          else -> given.optString(i)
        }
      }
      val out = way.invoke(real, *values.toTypedArray())
      JSONObject().put("v", if (out is Boolean || out is String) out else JSONObject.NULL).toString()
    } catch (_: Exception) {
      "{}"
    }
  }

  companion object {
    // a system too old to give it to one page only: no word, as it was before
    private val WORD = if (WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) java.util.UUID.randomUUID().toString() else ""

    fun open(web: WebView, name: String, real: Any) = web.addJavascriptInterface(Door(real), "__$name")

    fun giveWord(web: WebView) {
      if (WORD.isNotEmpty()) WebViewCompat.addDocumentStartJavaScript(web, "window.__bridgeKey='$WORD'", setOf("http://tauri.localhost", "https://tauri.localhost"))
    }
  }
}

/**
 * Refresh rate of the app window. "auto" (default): the display's fastest mode at the current resolution,
 * so the app follows the phone (90/120/144 Hz) instead of staying at 60 Hz. "60": the mode closest to 60 Hz
 * (saves battery). Battery saver or the system can still lower it; on a 60 Hz phone nothing changes.
 * The choice is kept in the app's preferences (Settings → Fluidità).
 */
fun applyRefreshMode(activity: Activity) {
  try {
    val mode = activity.getSharedPreferences("daemon", Context.MODE_PRIVATE).getString("refreshMode", "auto") ?: "auto"
    val d = if (Build.VERSION.SDK_INT >= 30) activity.display else @Suppress("DEPRECATION") activity.windowManager.defaultDisplay
    d ?: return
    val cur = d.mode
    val same = d.supportedModes.filter { it.physicalWidth == cur.physicalWidth && it.physicalHeight == cur.physicalHeight }
    val pick = if (mode == "60") same.minByOrNull { kotlin.math.abs(it.refreshRate - 60f) } else same.maxByOrNull { it.refreshRate }
    pick ?: return
    val lp = activity.window.attributes
    if (lp.preferredDisplayModeId != pick.modeId) {
      lp.preferredDisplayModeId = pick.modeId
      activity.window.attributes = lp
    }
  } catch (_: Exception) {}
}

/** Lets the web UI keep the app alive (foreground service + locks) while work is in progress. */
class PowerBridge(private val activity: Activity) {
  @Volatile private var busy = false
  @Volatile private var askedNotif = false

  /** "auto" = follow the screen's highest refresh rate, "60" = fixed 60 Hz. */
  @JavascriptInterface
  fun setRefreshMode(mode: String) {
    activity.getSharedPreferences("daemon", Context.MODE_PRIVATE).edit().putString("refreshMode", if (mode == "60") "60" else "auto").apply()
    activity.runOnUiThread { applyRefreshMode(activity) }
  }

  @JavascriptInterface
  fun setBusy(isBusy: Boolean, label: String): String {
    return try {
      if (isBusy == busy && !isBusy) return "ok"
      busy = isBusy
      val ctx = activity.applicationContext
      if (isBusy) {
        if (Build.VERSION.SDK_INT >= 33 && !askedNotif &&
          ContextCompat.checkSelfPermission(ctx, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
          askedNotif = true
          activity.runOnUiThread {
            ActivityCompat.requestPermissions(activity, arrayOf(Manifest.permission.POST_NOTIFICATIONS), 4712)
          }
        }
        val i = Intent(ctx, KeepAliveService::class.java).putExtra(KeepAliveService.EXTRA_LABEL, label)
        ContextCompat.startForegroundService(ctx, i)
      } else {
        val i = Intent(ctx, KeepAliveService::class.java)
        // already closed by the system, with the app behind: Android does not let it start again, not even to stop
        try { ctx.startService(i.setAction(KeepAliveService.ACTION_STOP)) } catch (_: Exception) { ctx.stopService(i) }
      }
      "ok"
    } catch (e: Exception) {
      "err:" + (e.message ?: e.javaClass.simpleName)
    }
  }

  /** How much of the page is under the clock and under the line of the gestures, and how many of these make a point: "top,bottom,density". */
  @JavascriptInterface
  fun bars(): String = "${Page.top},${Page.bottom},${Page.density}"

  /** The colour behind the page (on the side of the camera, and while the app opens), kept for the next time; and whether the
   *  clock above and the line of the gestures below lie on something light. */
  @JavascriptInterface
  fun setBars(color: String, ground: Boolean, lightTop: Boolean, lightBottom: Boolean) {
    val c = try { Color.parseColor(color) } catch (_: Exception) { return }
    activity.runOnUiThread {
      activity.findViewById<View>(android.R.id.content).setBackgroundColor(c)
      if (ground) Looks.keep(activity, c)
      WindowInsetsControllerCompat(activity.window, activity.findViewById(android.R.id.content)).apply {
        isAppearanceLightStatusBars = lightTop
        isAppearanceLightNavigationBars = lightBottom
      }
    }
  }

  /** The agent waits for a yes / no and the app is not in front. */
  @JavascriptInterface
  fun askPermission(id: String, label: String) = PermissionNotice.show(activity.applicationContext, id, label.take(300))

  /** A question of the agent (a JSON list of suggested answers), to answer from the notification. */
  @JavascriptInterface
  fun askQuestion(id: String, label: String, options: String) {
    val l = try { JSONArray(options) } catch (_: Exception) { JSONArray() }
    PermissionNotice.show(activity.applicationContext, id, label.take(300), (0 until minOf(l.length(), 4)).map { l.optString(it).take(80) })
  }

  /** The next thing the bot has to do (milliseconds, 0 = none), whether it is on, and whether it lives on another device. */
  @JavascriptInterface
  fun botAlarm(next: String, on: Boolean, away: Boolean) {
    val ctx = activity.applicationContext
    val at = next.toLongOrNull() ?: 0L
    val now = System.currentTimeMillis()
    // the chats of the user go from a device to the other: their questions are looked for also without the bot
    val follow = !java.io.File(Bot.dir(ctx), "not_shared.txt").exists()
    if (!on) {
      if (follow) Bot.schedule(ctx, now + 15 * 60 * 1000L, look = true) else Bot.schedule(ctx, 0L)
    } else if (away) {
      // Bot lives on another device (PC/server): keep a fast periodic wakeup for replies/updates,
      // and use look = false whenever a local reminder or failover job is due before then.
      val lookAt = now + 2 * 60 * 1000L
      val localDue = at > 0L && at <= lookAt
      Bot.schedule(ctx, if (localDue) at else lookAt, look = !localDue)
    } else {
      // Bot lives here: wake on time for local tasks/reminders, and at least every 15 min to pick up PC edits.
      val syncAt = now + 15 * 60 * 1000L
      val localDue = at > 0L && at <= syncAt
      Bot.schedule(ctx, if (localDue) at else syncAt, look = !localDue)
    }
    BotLook.keep(ctx, on || follow, away || follow)
  }

  /** The app goes behind, and a chat is at work on the computer. */
  @JavascriptInterface
  fun followChats() = Bot.followSoon(activity.applicationContext)

  /** Which page of the app is on the screen: what the bot says is not notified to who is reading it. */
  @JavascriptInterface
  fun pageIs(name: String) { Page.at = name }

  /** Something the bot has said while the app is open. */
  @JavascriptInterface
  fun botNotice(said: String) = try { BotNotice.show(activity.applicationContext, JSONObject(said)) } catch (_: Exception) {}

  /** The bot speaks with notifications: Android asks the user, once. */
  @JavascriptInterface
  fun askNotices() {
    if (Build.VERSION.SDK_INT < 33 || ContextCompat.checkSelfPermission(activity, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED) return
    activity.runOnUiThread { ActivityCompat.requestPermissions(activity, arrayOf(Manifest.permission.POST_NOTIFICATIONS), 4712) }
  }

  /** What stops the bot on this phone: "notices" = its notifications are off, "battery" = Android battery
   *  optimization / background restriction can hold or drop alarms when the app is closed. "" = nothing. */
  @JavascriptInterface
  fun botStopped(): String {
    if (!androidx.core.app.NotificationManagerCompat.from(activity).areNotificationsEnabled()) return "notices"
    val restricted = Build.VERSION.SDK_INT >= 28 && (activity.getSystemService(Context.ACTIVITY_SERVICE) as android.app.ActivityManager).isBackgroundRestricted
    val pm = activity.getSystemService(Context.POWER_SERVICE) as android.os.PowerManager
    val optimized = Build.VERSION.SDK_INT >= 23 && !pm.isIgnoringBatteryOptimizations(activity.packageName)
    return if (restricted || optimized) "battery" else ""
  }

  /** The page of the system where the user can change that. */
  @JavascriptInterface
  fun openAppSettings(what: String) {
    val i = if (what == "notices" && Build.VERSION.SDK_INT >= 26) Intent(android.provider.Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(android.provider.Settings.EXTRA_APP_PACKAGE, activity.packageName)
      else Intent(android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS, android.net.Uri.fromParts("package", activity.packageName, null))
    activity.runOnUiThread { try { activity.startActivity(i) } catch (_: Exception) {} }
  }

  /** Where a notification wants the app to open ("bot", "chat:<id>"), once. */
  @JavascriptInterface
  fun takeOpen(): String = Page.openAt.also { Page.openAt = "" }

  @JavascriptInterface
  fun clearPermission(id: String) = PermissionNotice.clear(activity.applicationContext, id)

  /** Starts 16 kHz mono PCM microphone capture for local TinyASR dictation. Returns "ok", "ask", or "err:<msg>". */
  @JavascriptInterface
  fun voiceStart(): String = VoiceRecorder.start(activity)

  /** The same for who talks with the agent: what comes out of the speaker is taken away from what is heard, and the screen
   *  stays on. */
  @JavascriptInterface
  fun voiceStartTalk(): String = VoiceRecorder.start(activity, talk = true).also { if (it == "ok") awake(true) }

  /** Stops microphone capture cleanly. */
  @JavascriptInterface
  fun voiceStop() { VoiceRecorder.stop(); awake(false) }

  private fun awake(on: Boolean) = activity.runOnUiThread {
    val f = android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON
    if (on) activity.window.addFlags(f) else activity.window.clearFlags(f)
  }

  /** Says a sentence with the voice of the phone; `window.onSpoken(id, ok)` when it is over. "ok", or why not. */
  @JavascriptInterface
  fun ttsSpeak(id: String, text: String, lang: String): String = Speaker.say(activity.applicationContext, id, text, lang)

  @JavascriptInterface
  fun ttsStop() = Speaker.hush()

  /** Where the phone keeps its voices: each language is added there. */
  @JavascriptInterface
  fun ttsVoices() = activity.runOnUiThread {
    for (action in listOf("com.android.settings.TTS_SETTINGS", android.provider.Settings.ACTION_ACCESSIBILITY_SETTINGS)) {
      try { activity.startActivity(android.content.Intent(action)); break } catch (_: Exception) {}
    }
  }

  /** Light haptic feedback through the system (no permission, follows the phone's touch-vibration setting).
   *  "tick" = one streamed piece of text, "tap" = a button, "send", "done", "error". */
  @JavascriptInterface
  fun haptic(kind: String) {
    val c = when (kind) {
      "tick" -> if (Build.VERSION.SDK_INT >= 27) HapticFeedbackConstants.TEXT_HANDLE_MOVE else HapticFeedbackConstants.CLOCK_TICK
      "send", "done" -> if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.CONFIRM else HapticFeedbackConstants.VIRTUAL_KEY
      "error" -> if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.REJECT else HapticFeedbackConstants.LONG_PRESS
      else -> HapticFeedbackConstants.KEYBOARD_TAP
    }
    activity.runOnUiThread {
      @Suppress("DEPRECATION")
      activity.window.decorView.performHapticFeedback(c, HapticFeedbackConstants.FLAG_IGNORE_VIEW_SETTING)
    }
  }
}

/** The colour of the app's theme, light or dark whatever the phone has: Android draws with it while the page is not there yet. */
object Looks {
  private fun kept(ctx: Context) = ctx.getSharedPreferences("daemon", Context.MODE_PRIVATE)
  fun ground(ctx: Context): Int = kept(ctx).getInt("ground", Color.parseColor("#1d1a19"))
  fun light(ctx: Context): Boolean = androidx.core.graphics.ColorUtils.calculateLuminance(ground(ctx)) > 0.5
  private var told: Int? = null
  fun keep(activity: Activity, color: Int) {
    if (color == told) return
    told = color
    kept(activity).edit().putInt("ground", color).apply()
    // the first thing on the screen the next time, drawn by the system, that forgets it when the app is updated
    if (Build.VERSION.SDK_INT >= 31) activity.splashScreen.setSplashScreenTheme(if (light(activity)) R.style.Splash_Light else R.style.Splash_Dark)
  }
}

/**
 * Native file actions for documents created by the in-app agent.
 * Files live in the app-private workspace, so other apps can only read them through a
 * FileProvider content:// URI (a plain file:// path is rejected by Android 7+).
 * Only files inside this app's own workspace/cache folders are accepted, so a web page shown
 * in an iframe can never use the bridge to read other private app data (e.g. the login store).
 */
class FileBridge(private val activity: Activity) {
  private fun allowed(f: File): Boolean {
    if (!f.isFile) return false
    val canon = f.canonicalPath
    val roots = listOfNotNull(
      File(activity.applicationInfo.dataDir, "workspace"),
      File(activity.applicationInfo.dataDir, "gallery"),
      activity.cacheDir,
      activity.getExternalFilesDir(null),
      PhoneFolder.chosen(activity),
    ).map { it.canonicalPath + File.separator }
    return roots.any { canon.startsWith(it) }
  }

  /** Choose a folder of the phone for the agent; the answer comes to window.onFolderPicked(path, error). */
  @JavascriptInterface
  fun pickFolder() {
    activity.runOnUiThread { if (PhoneFolder.hasAccess(activity)) PhoneFolder.pick(activity) else PhoneFolder.askAccess(activity) }
  }

  @JavascriptInterface
  fun hasFolderAccess(): Boolean = PhoneFolder.hasAccess(activity)

  /** What other apps shared with Daemon since the last call. */
  @JavascriptInterface
  fun takeShared(): String = ShareInbox.take(activity.applicationContext)

  private fun mimeOf(f: File): String {
    val ext = f.extension.lowercase()
    return MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) ?: when (ext) {
      "md", "py", "rs", "js", "ts", "json", "log", "csv", "yml", "yaml", "toml", "sh" -> "text/plain"
      else -> "application/octet-stream"
    }
  }

  private fun sharedCopy(f: File): File {
    val dir = File(activity.cacheDir, "shared")
    dir.mkdirs()
    val cutoff = System.currentTimeMillis() - 24 * 3600 * 1000L
    dir.listFiles()?.let { files ->
      files.filter { it.lastModified() < cutoff }.forEach { it.delete() }
      val remain = dir.listFiles()?.sortedByDescending { it.lastModified() } ?: emptyList()
      remain.drop(16).forEach { it.delete() }
    }
    val dst = File(dir, f.name)
    if (f.canonicalPath != dst.canonicalPath) f.copyTo(dst, overwrite = true)
    return dst
  }

  private fun contentUri(f: File) =
    FileProvider.getUriForFile(activity, activity.packageName + ".fileprovider", f)

  @JavascriptInterface
  fun openFile(path: String): String {
    return try {
      val src = File(path)
      if (!allowed(src)) return "err:Percorso non consentito o file inesistente"
      val target = sharedCopy(src)
      val view = Intent(Intent.ACTION_VIEW)
        .setDataAndType(contentUri(target), mimeOf(target))
        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
      val chooser = Intent.createChooser(view, "Apri ${target.name} con")
      activity.runOnUiThread { try { activity.startActivity(chooser) } catch (_: Exception) {} }
      "ok"
    } catch (e: Exception) {
      "err:" + (e.message ?: e.javaClass.simpleName)
    }
  }

  @JavascriptInterface
  fun shareFile(path: String): String {
    return try {
      val src = File(path)
      if (!allowed(src)) return "err:Percorso non consentito o file inesistente"
      val target = sharedCopy(src)
      val send = Intent(Intent.ACTION_SEND)
        .setType(mimeOf(target))
        .putExtra(Intent.EXTRA_STREAM, contentUri(target))
        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
      activity.runOnUiThread { try { activity.startActivity(Intent.createChooser(send, "Condividi ${target.name}")) } catch (_: Exception) {} }
      "ok"
    } catch (e: Exception) {
      "err:" + (e.message ?: e.javaClass.simpleName)
    }
  }

  /** The versions of the app that it has put among the downloads itself: never one that the user took from the browser. */
  private fun myUpdates(): List<Triple<android.net.Uri, String, Long>> {
    if (Build.VERSION.SDK_INT < 29) return emptyList()
    val at = MediaStore.Downloads.EXTERNAL_CONTENT_URI
    val out = mutableListOf<Triple<android.net.Uri, String, Long>>()
    activity.contentResolver.query(at, arrayOf(MediaStore.MediaColumns._ID, MediaStore.MediaColumns.DISPLAY_NAME, MediaStore.MediaColumns.SIZE),
      "${MediaStore.MediaColumns.OWNER_PACKAGE_NAME} = ? AND ${MediaStore.MediaColumns.DISPLAY_NAME} LIKE 'prometio-beta-%.apk'", arrayOf(activity.packageName), null)?.use { c ->
      while (c.moveToNext()) out.add(Triple(android.content.ContentUris.withAppendedId(at, c.getLong(0)), c.getString(1) ?: "", c.getLong(2)))
    }
    return out
  }

  /** The new version is in: its file among the downloads is of no use any more. */
  @JavascriptInterface
  fun forgetUpdates() {
    try { for ((uri, _, _) in myUpdates()) activity.contentResolver.delete(uri, null, null) } catch (_: Exception) {}
  }

  /** A new version of the app, downloaded and checked by update.rs, is put among the downloads and they are opened: the user
   *  touches it, and Android takes it only with the signature this one has. The app itself installs nothing, and has no
   *  permission to. `words` = what to do there, said over that page. "ok:<name of the file>", "page" = not on this Android. */
  @JavascriptInterface
  fun showUpdate(path: String, words: String): String {
    return try {
      val f = File(path)
      if (!f.isFile || f.extension != "apk" || f.canonicalFile.parentFile != File(activity.cacheDir, "update").canonicalFile) return "err:Percorso non consentito o file inesistente"
      if (Build.VERSION.SDK_INT < 29) return "page"
      val resolver = activity.contentResolver
      val there = myUpdates()
      var name = there.firstOrNull { it.third == f.length() && it.second == f.name }?.second
      if (name == null) {
        for ((uri, _, _) in there) resolver.delete(uri, null, null)
        val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, ContentValues().apply {
          put(MediaStore.MediaColumns.DISPLAY_NAME, f.name)
          put(MediaStore.MediaColumns.MIME_TYPE, "application/vnd.android.package-archive")
          put(MediaStore.MediaColumns.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS)
          put(MediaStore.MediaColumns.IS_PENDING, 1)
        }) ?: return "err:Impossibile creare il file in Download"
        try {
          (resolver.openOutputStream(uri) ?: throw java.io.IOException("Impossibile scrivere in Download")).use { o -> f.inputStream().use { it.copyTo(o) } }
          resolver.update(uri, ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }, null, null)
        } catch (e: Exception) {
          try { resolver.delete(uri, null, null) } catch (_: Exception) {}
          throw e
        }
        // with one of the user already there, Android gives it another name
        name = resolver.query(uri, arrayOf(MediaStore.MediaColumns.DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null } ?: f.name
      }
      activity.runOnUiThread {
        try {
          activity.startActivity(Intent(android.app.DownloadManager.ACTION_VIEW_DOWNLOADS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
          android.widget.Toast.makeText(activity.applicationContext, words.replace(f.name, name), android.widget.Toast.LENGTH_LONG).show()
        } catch (_: Exception) {} // no such page on this phone: the card says where the file is
      }
      "ok:$name"
    } catch (e: Exception) {
      "err:" + (e.message ?: e.javaClass.simpleName)
    }
  }

  /** Copies the file to the public Download/ColabAI folder; returns "ok:<where>" or "err:<msg>". */
  @JavascriptInterface
  fun saveToDownloads(path: String): String {
    return try {
      val src = File(path)
      if (!allowed(src)) return "err:Percorso non consentito o file inesistente"
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        val values = ContentValues().apply {
          put(MediaStore.MediaColumns.DISPLAY_NAME, src.name)
          put(MediaStore.MediaColumns.MIME_TYPE, mimeOf(src))
          put(MediaStore.MediaColumns.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS + "/ColabAI")
        }
        val resolver = activity.contentResolver
        val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
          ?: return "err:Impossibile creare il file in Download"
        try {
          val out = resolver.openOutputStream(uri) ?: run {
            resolver.delete(uri, null, null)
            return "err:Impossibile scrivere in Download"
          }
          out.use { o -> src.inputStream().use { it.copyTo(o) } }
        } catch (e: Exception) {
          try { resolver.delete(uri, null, null) } catch (_: Exception) {}
          throw e
        }
        "ok:Download/ColabAI/${src.name}"
      } else {
        // Android 7-9: app-specific external Downloads folder (no storage permission needed)
        val dir = File(activity.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS), "ColabAI")
        dir.mkdirs()
        val dst = File(dir, src.name)
        src.copyTo(dst, overwrite = true)
        "ok:" + dst.absolutePath
      }
    } catch (e: Exception) {
      "err:" + (e.message ?: e.javaClass.simpleName)
    }
  }

  /** Copies an image or video from the local gallery into Pictures/Movies/Colab AI via MediaStore. */
  @JavascriptInterface
  fun saveToGallery(path: String, isVideo: Boolean): String {
    return try {
      val src = File(path)
      if (!allowed(src)) return "err:Percorso non consentito o file inesistente"
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        val baseDir = if (isVideo) Environment.DIRECTORY_MOVIES else Environment.DIRECTORY_PICTURES
        val values = ContentValues().apply {
          put(MediaStore.MediaColumns.DISPLAY_NAME, src.name)
          put(MediaStore.MediaColumns.MIME_TYPE, mimeOf(src))
          put(MediaStore.MediaColumns.RELATIVE_PATH, "$baseDir/Colab AI")
        }
        val resolver = activity.contentResolver
        val collection = if (isVideo) {
          MediaStore.Video.Media.EXTERNAL_CONTENT_URI
        } else {
          MediaStore.Images.Media.EXTERNAL_CONTENT_URI
        }
        val uri = resolver.insert(collection, values)
          ?: return "err:Impossibile salvare nella galleria"
        try {
          val out = resolver.openOutputStream(uri) ?: run {
            resolver.delete(uri, null, null)
            return "err:Impossibile scrivere il file"
          }
          out.use { o -> src.inputStream().use { it.copyTo(o) } }
        } catch (e: Exception) {
          try { resolver.delete(uri, null, null) } catch (_: Exception) {}
          throw e
        }
        "ok:${if (isVideo) "Movies" else "Pictures"}/Colab AI/${src.name}"
      } else {
        val baseDir = if (isVideo) Environment.DIRECTORY_MOVIES else Environment.DIRECTORY_PICTURES
        val dir = File(activity.getExternalFilesDir(baseDir), "Colab AI")
        dir.mkdirs()
        val dst = File(dir, src.name)
        src.copyTo(dst, overwrite = true)
        "ok:" + dst.absolutePath
      }
    } catch (e: Exception) {
      "err:" + (e.message ?: e.javaClass.simpleName)
    }
  }
}


/**
 * In-app browser the chat agent can drive: a native WebView shown over the app (with a bar to
 * hide it). The agent's scripts run in it with evaluateJavascript and the result goes back to the
 * app UI through window.__abDone(req, ok, data). It has no bridge objects of its own, so pages
 * loaded in it can't reach the app's files or settings.
 * Without an activity it is the browser of the bot with the app closed: the same page, in no window.
 */
class AgentBrowserBridge(private val ctx: Context, private val activity: MainActivity?, private val appView: WebView?) {
  /** The answers, when there is no page of the app to give them to: the bot with the app closed (Bot.kt). */
  var answer: ((Long, Boolean, String) -> Unit)? = null

  /** What goes in the pages of this device before their own scripts (src/page/hook.js). */
  private var hook = ""

  @JavascriptInterface
  fun setHook(js: String) { hook = js }

  /**
   * The agent taps and writes without the user: a keyboard that comes up, or the focus taken away from the message the
   * user is writing, would be in the way.
   */
  private inner class AgentWeb(ctx: Context) : WebView(ctx) {
    override fun onCheckIsTextEditor(): Boolean = userShown && super.onCheckIsTextEditor()
    override fun onCreateInputConnection(attrs: android.view.inputmethod.EditorInfo): android.view.inputmethod.InputConnection? =
      if (userShown) super.onCreateInputConnection(attrs) else null
    // whoever asks something of the page finds it awake
    override fun evaluateJavascript(script: String, back: android.webkit.ValueCallback<String>?) { wake(); super.evaluateJavascript(script, back) }
    override fun loadUrl(url: String) { wake(); super.loadUrl(url) }
    override fun reload() { wake(); super.reload() }
    override fun dispatchTouchEvent(e: android.view.MotionEvent?): Boolean { wake(); return super.dispatchTouchEvent(e) }
  }

  // All the pages of an app are drawn by the same process: a game left behind the chat, that nobody looks at, would slow down
  // everything. With the agent done and the user elsewhere the page is put to rest (no frames, hardly any timers).
  private var resting = false
  private val rest = Runnable { if (!userShown && !busy && !resting) { resting = true; web?.onPause() } }
  private fun wake() {
    if (resting) { resting = false; web?.onResume() }
    ui.removeCallbacks(rest)
    if (!userShown) ui.postDelayed(rest, 4000)
  }

  // ads and trackers (StevenBlack/hosts, MIT): requests to these hosts get an empty answer
  @Volatile private var blocked: Set<String> = emptySet()
  @Volatile private var adblockOn = true

  private fun isBlocked(host: String?): Boolean {
    if (!adblockOn || host == null) return false
    var h = host.lowercase().trimEnd('.')
    while (true) {
      if (blocked.contains(h)) return true
      val i = h.indexOf('.')
      if (i < 0 || h.indexOf('.', i + 1) < 0) return false
      h = h.substring(i + 1)
    }
  }

  @JavascriptInterface
  fun setAdblock(path: String, on: Boolean) {
    adblockOn = on
    Thread {
      try {
        val f = java.io.File(path)
        if (f.exists()) blocked = f.useLines { seq -> seq.filter { it.isNotBlank() }.toHashSet() }
      } catch (_: Exception) {}
    }.start()
  }

  private var panel: LinearLayout? = null
  private var web: WebView? = null
  private var titleView: TextView? = null
  private var hostView: TextView? = null
  private var dotView: View? = null
  private var headView: LinearLayout? = null
  private var hideBtn: TextView? = null
  private var againBtn: TextView? = null
  private var errorsBtn: TextView? = null
  private var prevBtn: TextView? = null
  private var nextBtn: TextView? = null
  private var askBtn: TextView? = null
  private var writeView: android.widget.EditText? = null
  private var textsView: View? = null
  @Volatile private var loading = false
  private var cardView: FrameLayout? = null
  // the browser is on screen only when the user asks (globe button); the agent works on it while it is
  // hidden: then it stays full size *behind* the app (screenshots and touches need a laid-out page)
  @Volatile private var userShown = false
  @Volatile private var busy = false
  @Volatile private var dark = true

  private fun dp(n: Int): Int = (n * dens()).toInt()
  private fun col(hex: String) = Color.parseColor(hex)
  private fun round(color: Int, radius: Int) = android.graphics.drawable.GradientDrawable().apply { setColor(color); cornerRadius = dp(radius).toFloat() }

  /** The words of the bar in the language of the app, that only its page knows. */
  private var words = JSONObject()
  private fun say(it: String): String = words.optString(it).ifEmpty { it }

  @JavascriptInterface
  fun setWords(json: String) {
    ui.post { words = try { JSONObject(json) } catch (_: Exception) { JSONObject() }; applyTheme() }
  }

  /** Colours of the app theme (Blockit style): canvas, tiles, selected, orange, text, muted. And its words. */
  private fun applyTheme() {
    hideBtn?.text = say("Nascondi")
    askBtn?.text = say("Chiedi all'agente")
    writeView?.hint = say("Cerca o scrivi un indirizzo")
    for ((v, s) in listOf(prevBtn to "Pagina precedente", nextBtn to "Pagina successiva", askBtn to "Chiedi all'agente di questa pagina", textsView to "Scrivi un indirizzo")) v?.contentDescription = say(s)
    val canvas = col(if (dark) "#1d1a19" else "#e9e9e9")
    val tile = col(if (dark) "#2b2726" else "#ffffff")
    val sel = col(if (dark) "#bfb3af" else "#4a4545")
    val onSel = col(if (dark) "#1d1a19" else "#ffffff")
    val text = col(if (dark) "#f3ece8" else "#1d1a19")
    val muted = col(if (dark) "#a39893" else "#7a7372")
    val orange = col(if (dark) "#ff6a3d" else "#f4511e")
    panel?.setBackgroundColor(canvas)
    headView?.background = round(tile, 18)
    cardView?.background = round(tile, 18)
    titleView?.setTextColor(text)
    hostView?.setTextColor(muted)
    hideBtn?.background = round(tile, 16)
    hideBtn?.setTextColor(text)
    againBtn?.background = round(canvas, 12)
    againBtn?.setTextColor(text)
    for (b in listOf(prevBtn, nextBtn)) { b?.background = round(canvas, 12); b?.setTextColor(text) }
    askBtn?.background = round(sel, 16)
    askBtn?.setTextColor(onSel)
    writeView?.apply { background = round(canvas, 12); setTextColor(text); setHintTextColor(muted); highlightColor = Color.argb(90, Color.red(orange), Color.green(orange), Color.blue(orange)) }
    prevBtn?.alpha = if (web?.canGoBack() == true) 1f else .35f
    nextBtn?.visibility = if (web?.canGoForward() == true) View.VISIBLE else View.GONE
    againBtn?.text = if (loading) "✕" else "↻"
    againBtn?.contentDescription = say(if (loading) "Ferma il caricamento" else "Ricarica la pagina")
    errorsBtn?.background = round(orange, 12)
    errorsBtn?.setTextColor(col(if (dark) "#1d1a19" else "#ffffff"))
    dotView?.background = android.graphics.drawable.GradientDrawable().apply {
      shape = android.graphics.drawable.GradientDrawable.OVAL
      setColor(if (busy) orange else muted)
    }
    hostView?.text = (if (busy) say("L'agente sta navigando") + " · " else "") + (web?.url?.let { android.net.Uri.parse(it).host } ?: "")
  }

  /** Front (user wants to see it) or behind the app (hidden, still usable by the agent). */
  private fun applyMode() {
    val p = panel ?: return
    p.visibility = View.VISIBLE
    p.z = if (userShown) 10f else -10f
    p.importantForAccessibility = if (userShown) View.IMPORTANT_FOR_ACCESSIBILITY_AUTO else View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
    p.isClickable = userShown
    wake()
    val js = "window.__abShown && window.__abShown(" + userShown + ")"
    appView?.evaluateJavascript(js, null)
    ui.removeCallbacks(countErrors)
    if (userShown) ui.post(countErrors) else if (web?.hasFocus() == true) appView?.requestFocus()
  }

  /** In a page of this device: how many errors its console has, while the user is looking. */
  private val countErrors = object : Runnable {
    override fun run() {
      if (!userShown) return
      web?.evaluateJavascript("window.__daemon?window.__daemon.log.filter(function(x){return x.kind==='error'}).length:0") { r ->
        val n = r?.toIntOrNull() ?: 0
        errorsBtn?.visibility = if (n > 0) View.VISIBLE else View.GONE
        errorsBtn?.text = if (n == 1) say("1 errore") else say("{0} errori").replace("{0}", "$n")
      }
      ui.postDelayed(this, 1500)
    }
  }

  private fun reply(req: Long, ok: Boolean, data: String) {
    answer?.let { it(req, ok, data); return }
    val js = "window.__abDone && window.__abDone(" + req + "," + ok + "," + JSONObject.quote(data) + ")"
    ui.post { appView?.evaluateJavascript(js, null) }
  }

  /** The page itself: the web only, no door to the app, no advertising. */
  @SuppressLint("SetJavaScriptEnabled")
  private fun page(): WebView {
    val w = AgentWeb(ctx)
    w.settings.javaScriptEnabled = true
    w.settings.domStorageEnabled = true
    // only the web: a page cannot lead it to the files of the app or of the phone (what the agent makes has a server, preview.rs)
    w.settings.allowFileAccess = false
    w.settings.allowContentAccess = false
    // a site made for computers is seen whole, and can be made bigger with two fingers
    w.settings.useWideViewPort = true
    w.settings.loadWithOverviewMode = true
    w.settings.builtInZoomControls = true
    w.settings.displayZoomControls = false
    if (hook.isNotEmpty() && WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) {
      WebViewCompat.addDocumentStartJavaScript(w, hook, setOf("*")) // it looks at the address by itself
    }
    // the questions of the pages (alert, confirm) and their "choose a file"
    w.webChromeClient = object : WebChromeClient() {
      override fun onShowFileChooser(view: WebView?, back: android.webkit.ValueCallback<Array<android.net.Uri>>, how: FileChooserParams): Boolean {
        if (!userShown) { back.onReceiveValue(null); return true } // nobody is there to choose
        return (activity ?: return false).chooseFile(how.createIntent()) { code, data -> back.onReceiveValue(FileChooserParams.parseResult(code, data)) }
      }
    }
    w.settings.mixedContentMode = WebSettings.MIXED_CONTENT_COMPATIBILITY_MODE
    w.webViewClient = object : WebViewClient() {
      override fun onPageStarted(view: WebView?, url: String?, icon: Bitmap?) { loading = true; applyTheme() }
      // the process that draws it has fallen (a page too heavy): the page goes, the app stays, the next one is made anew
      override fun onRenderProcessGone(view: WebView, detail: android.webkit.RenderProcessGoneDetail): Boolean {
        if (view === web) {
          userShown = false
          loading = false
          (panel?.parent as? ViewGroup)?.removeView(panel)
          panel = null
          web = null
          resting = false
        }
        view.destroy()
        return true
      }
      // also the pages that change address without being loaded again: the message to the agent says which one is in view
      override fun doUpdateVisitedHistory(view: WebView?, url: String?, again: Boolean) { applyTheme(); at(url) }
      override fun onPageFinished(view: WebView?, url: String?) { loading = false; titleView?.text = view?.title?.takeIf { it.isNotBlank() } ?: url ?: ""; applyTheme() }
      override fun shouldInterceptRequest(view: WebView?, request: android.webkit.WebResourceRequest?): android.webkit.WebResourceResponse? {
        if (request != null && isBlocked(request.url?.host)) {
          return android.webkit.WebResourceResponse("text/plain", "utf-8", java.io.ByteArrayInputStream(ByteArray(0)))
        }
        return super.shouldInterceptRequest(view, request)
      }
      // "intent:", "market:", "tel:"… would open other apps: not for a page the agent is reading
      override fun shouldOverrideUrlLoading(view: WebView?, request: android.webkit.WebResourceRequest?): Boolean =
        request?.url?.scheme?.lowercase() !in listOf("http", "https", "about", "blob", "data")
    }
    // files the page downloads go to the public Download folder; the agent asks for them with downloads()
    w.setDownloadListener { url, ua, cd, mime, _ ->
      if (url.startsWith("blob:") || url.startsWith("data:")) { keep(w, url, cd, mime); return@setDownloadListener }
      try {
        val name = URLUtil.guessFileName(url, cd, mime.takeUnless { it.isNullOrEmpty() || it.endsWith("/octet-stream") }) // "unknown" would turn a.txt into a.bin
        val req = DownloadManager.Request(android.net.Uri.parse(url))
        if (!mime.isNullOrEmpty()) req.setMimeType(mime)
        CookieManager.getInstance().getCookie(url)?.let { req.addRequestHeader("Cookie", it) }
        if (!ua.isNullOrEmpty()) req.addRequestHeader("User-Agent", ua)
        req.setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED)
        req.setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, name)
        val dm = ctx.getSystemService(Context.DOWNLOAD_SERVICE) as DownloadManager
        val id = dm.enqueue(req)
        val path = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), name).absolutePath
        dls.add(JSONObject().put("id", id).put("url", url).put("path", path))
      } catch (e: Exception) {
        dls.add(JSONObject().put("id", -1L).put("url", url).put("path", "").put("error", e.message ?: "errore"))
      }
    }
    return w
  }

  /** A file the page has made by itself: the system only downloads from the network, so it is asked to the page and saved here. */
  private fun keep(w: WebView, url: String, cd: String?, mime: String?) {
    val d = JSONObject().put("id", -2L).put("url", if (url.startsWith("data:")) "data:" else url).put("path", "")
    dls.add(d)
    val slot = "__ab" + System.nanoTime()
    w.evaluateJavascript(
      "(function(){var u=" + JSONObject.quote(url) + ",s=window['$slot']={},m=window.__daemon;(async function(){try{" +
        "var b=(m&&m.made&&m.made(u))||await(await fetch(u)).blob();if(b.size>64e6)throw 'troppo grande';" +
        "var a=[].slice.call(document.querySelectorAll('a[download]')).filter(function(x){return x.href===u})[0];" +
        "s.name=(m&&m.nameOf&&m.nameOf(u))||(a&&a.download)||'';s.type=b.type||'';" +
        "var f=new FileReader();f.onload=function(){s.data=String(f.result).split(',')[1]||''};f.onerror=function(){s.err='non letto'};f.readAsDataURL(b)" +
        "}catch(e){s.err=String(e)}})()})()", null)
    var left = 200
    fun look() {
      w.evaluateJavascript("(function(){var s=window['$slot'];if(!s)return '{\"err\":\"pagina chiusa\"}';if(s.err===undefined&&s.data===undefined)return '';delete window['$slot'];return JSON.stringify(s)})()") { raw ->
        val said = try { org.json.JSONTokener(raw ?: "").nextValue() as? String ?: "" } catch (_: Exception) { "" }
        if (said.isEmpty()) { if (--left > 0) ui.postDelayed({ look() }, 150) else d.put("error", "nessuna risposta"); return@evaluateJavascript }
        Thread {
          try {
            val s = JSONObject(said)
            if (s.has("err")) throw Exception(s.optString("err"))
            val type = s.optString("type").substringBefore(';').ifEmpty { mime?.takeUnless { it.isEmpty() } ?: "application/octet-stream" }
            var name = s.optString("name").ifEmpty { URLUtil.guessFileName("http://x/file", cd, type) }
            name = name.replace(Regex("[\\\\/:*?\"<>|\\p{Cntrl}]"), "_").trimStart('.').take(120).ifEmpty { "file" }
            if (!name.contains('.')) android.webkit.MimeTypeMap.getSingleton().getExtensionFromMimeType(type)?.let { name = "$name.$it" }
            val path = intoDownloads(name, type, Base64.decode(s.getString("data"), Base64.DEFAULT))
            d.put("path", path).put("ok", true)
            ui.post { android.widget.Toast.makeText(ctx, "↓ Download/" + File(path).name, android.widget.Toast.LENGTH_LONG).show() }
          } catch (e: Exception) { d.put("error", e.message ?: "errore") }
        }.start()
      }
    }
    look()
  }

  /** → where it is. With a file of that name there already, the system gives it another one. */
  private fun intoDownloads(name: String, type: String, bytes: ByteArray): String {
    val folder = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS)
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
      val dir = ctx.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS) ?: folder // no permission is needed there
      dir.mkdirs()
      var f = File(dir, name)
      var n = 1
      while (f.exists()) f = File(dir, name.substringBeforeLast('.') + " (${n++})" + name.substringAfterLast('.', "").let { if (it.isEmpty()) "" else ".$it" })
      f.writeBytes(bytes)
      return f.absolutePath
    }
    val r = ctx.contentResolver
    val uri = r.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, ContentValues().apply {
      put(MediaStore.MediaColumns.DISPLAY_NAME, name)
      put(MediaStore.MediaColumns.MIME_TYPE, type)
      put(MediaStore.MediaColumns.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS)
    }) ?: throw Exception("non salvato")
    try { (r.openOutputStream(uri) ?: throw Exception("non salvato")).use { it.write(bytes) } } catch (e: Exception) { try { r.delete(uri, null, null) } catch (_: Exception) {}; throw e }
    val real = r.query(uri, arrayOf(MediaStore.MediaColumns.DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null }
    return File(folder, real ?: name).absolutePath
  }

  private fun at(url: String?) { if (url != null) appView?.evaluateJavascript("window.__abAt && window.__abAt(" + JSONObject.quote(url) + ")", null) }

  /** The title gives its place to the address, whole and chosen: to be copied or written over. */
  private fun write(on: Boolean) {
    val e = writeView ?: return
    val keys = ctx.getSystemService(Context.INPUT_METHOD_SERVICE) as android.view.inputmethod.InputMethodManager
    e.visibility = if (on) View.VISIBLE else View.GONE
    textsView?.visibility = if (on) View.GONE else View.VISIBLE
    if (on) { e.setText(web?.url?.takeIf { it.startsWith("http") } ?: ""); e.requestFocus(); e.selectAll(); keys.showSoftInput(e, 0) }
    else { keys.hideSoftInputFromWindow(e.windowToken, 0); if (e.hasFocus()) web?.requestFocus() }
  }

  /** The page of the app has understood what was written in the bar (asked_for in agent_tools.rs): an address, or a search. */
  @JavascriptInterface
  fun load(url: String) {
    ui.post { if (url.startsWith("https://") || url.startsWith("http://")) ensure().loadUrl(url) }
  }

  /** "back", "forward", "reload", "stop". */
  @JavascriptInterface
  fun go(req: Long, what: String) {
    ui.post {
      val w = web
      if (w == null) { reply(req, false, "Il browser non è aperto: usa prima browser_open."); return@post }
      when (what) { "back" -> w.goBack(); "forward" -> w.goForward(); "stop" -> w.stopLoading(); else -> w.reload() }
      reply(req, true, "ok")
    }
  }

  /** The bars of the system are over the app: here is how much of it they take. */
  fun room(top: Int, bottom: Int) { panel?.setPadding(dp(10), dp(8) + top, dp(10), dp(10) + bottom) }

  private fun ensure(): WebView {
    web?.let { return it }
    val activity = activity ?: return page().also {
      // as big as on a phone, laid out by hand: pictures and touches need it
      val (w, h) = dp(412) to dp(880)
      it.measure(View.MeasureSpec.makeMeasureSpec(w, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(h, View.MeasureSpec.EXACTLY))
      it.layout(0, 0, w, h)
      it.onResume()
      web = it
    }
    val root = activity.findViewById<FrameLayout>(android.R.id.content)
    val box = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
    // header tile: status dot · page title / "sta navigando" + site · Nascondi
    val bar = LinearLayout(activity).apply {
      orientation = LinearLayout.HORIZONTAL
      gravity = Gravity.CENTER_VERTICAL
      setPadding(dp(14), dp(8), dp(8), dp(8))
    }
    val dot = View(activity)
    bar.addView(dot, LinearLayout.LayoutParams(dp(9), dp(9)).apply { rightMargin = dp(11) })
    val texts = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
    val t = TextView(activity).apply {
      textSize = 14f
      maxLines = 1
      ellipsize = android.text.TextUtils.TruncateAt.END
      typeface = android.graphics.Typeface.create("sans-serif-medium", android.graphics.Typeface.NORMAL)
      text = "Browser dell'agente"
    }
    val host = TextView(activity).apply {
      textSize = 11.5f
      maxLines = 1
      ellipsize = android.text.TextUtils.TruncateAt.END
    }
    texts.addView(t)
    texts.addView(host)
    texts.isClickable = true
    texts.setOnClickListener { write(true) }
    bar.addView(texts, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply { rightMargin = dp(8) })
    val field = android.widget.EditText(activity).apply {
      setSingleLine()
      textSize = 14f
      inputType = android.text.InputType.TYPE_CLASS_TEXT or android.text.InputType.TYPE_TEXT_VARIATION_URI
      imeOptions = android.view.inputmethod.EditorInfo.IME_ACTION_GO or android.view.inputmethod.EditorInfo.IME_FLAG_NO_EXTRACT_UI
      setPadding(dp(12), dp(9), dp(12), dp(9))
      visibility = View.GONE
      setOnEditorActionListener { v, _, _ ->
        val said = v.text.toString().trim()
        write(false)
        if (said.isNotEmpty()) appView?.evaluateJavascript("window.__abTyped && window.__abTyped(" + JSONObject.quote(said) + ")", null)
        true
      }
      setOnFocusChangeListener { _, has -> if (!has) write(false) }
    }
    writeView = field
    textsView = texts
    bar.addView(field, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply { rightMargin = dp(8) })
    val close = TextView(activity).apply {
      text = "Nascondi"
      textSize = 13f
      typeface = android.graphics.Typeface.create("sans-serif-medium", android.graphics.Typeface.NORMAL)
      gravity = Gravity.CENTER
      setPadding(dp(16), dp(9), dp(16), dp(9))
      isClickable = true
      isFocusable = true
      setOnClickListener { userShown = false; applyMode() }
    }
    fun small(label: String, tap: () -> Unit) = TextView(activity).apply {
      text = label
      textSize = 13f
      typeface = close.typeface
      gravity = Gravity.CENTER
      setPadding(dp(13), dp(9), dp(13), dp(9))
      isClickable = true
      setOnClickListener { tap() }
    }
    // a sign, not a word: as big as a finger wants it
    fun sign(what: String, size: Float, tap: () -> Unit) = small(what, tap).apply { textSize = size; includeFontPadding = false; setPadding(0, 0, 0, 0) }
    val gap = { LinearLayout.LayoutParams(dp(40), dp(40)).apply { rightMargin = dp(6) } }
    // the errors go to the chat, where the agent can repair them
    errorsBtn = small("") { userShown = false; applyMode(); appView?.evaluateJavascript("window.__abErrors && window.__abErrors()", null) }.also { it.visibility = View.GONE }
    prevBtn = sign("‹", 26f) { web?.goBack() }.also { bar.addView(it, 0, gap()) }
    nextBtn = sign("›", 26f) { web?.goForward() }.also { bar.addView(it, 1, gap()) }
    againBtn = sign("↻", 20f) { if (loading) web?.stopLoading() else web?.reload() }.also { bar.addView(it, LinearLayout.LayoutParams(dp(40), dp(40))) }
    askBtn = small("Chiedi all'agente") { userShown = false; applyMode(); appView?.evaluateJavascript("window.__abAsk && window.__abAsk()", null) }
    // what is not about moving from a page to another is at the bottom, where the thumb is
    val foot = LinearLayout(activity).apply { orientation = LinearLayout.HORIZONTAL; setPadding(0, dp(8), 0, 0) }
    for ((i, b) in listOf(close, errorsBtn, askBtn).withIndex()) foot.addView(b, LinearLayout.LayoutParams(0, dp(48), if (i == 1) .7f else 1f).apply { if (i > 0) leftMargin = dp(8) })
    // the page sits in a rounded tile like the rest of the app
    val card = FrameLayout(activity).apply {
      clipToOutline = true
      outlineProvider = android.view.ViewOutlineProvider.BACKGROUND
    }
    val w = page()
    card.addView(w, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
    card.addOnLayoutChangeListener { _, l, _, r, _, ol, _, or, _ -> if (r - l != or - ol && trial != null) card.post { fit() } }
    box.addView(bar, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
    box.addView(card, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f).apply { topMargin = dp(8) })
    box.addView(foot, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
    root.addView(box, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
    panel = box
    room(Page.top, Page.bottom)
    web = w
    titleView = t
    hostView = host
    dotView = dot
    headView = bar
    hideBtn = close
    cardView = card
    applyTheme()
    applyMode()
    if (trial != null) fit()
    return w
  }

  @JavascriptInterface
  fun open(req: Long, url: String) {
    ui.post {
      try {
        if (!url.startsWith("http://") && !url.startsWith("https://")) { reply(req, false, "Il browser apre solo indirizzi http e https."); return@post }
        val w = ensure()
        applyMode() // never brought to the front by the agent: only the user's globe button shows it
        w.loadUrl(url)
        reply(req, true, "ok")
      } catch (e: Exception) {
        reply(req, false, e.message ?: "errore")
      }
    }
  }

  @JavascriptInterface
  fun eval(req: Long, js: String) {
    ui.post {
      val w = web
      if (w == null) { reply(req, false, "Il browser non è aperto: usa prima browser_open."); return@post }
      w.evaluateJavascript(js) { raw ->
        // evaluateJavascript returns the value JSON-encoded: unwrap strings
        val out = try {
          if (raw != null && raw.startsWith("\"")) JSONObject("{\"v\":$raw}").getString("v") else (raw ?: "")
        } catch (e: Exception) { raw ?: "" }
        reply(req, true, out)
      }
    }
  }

  // ---------------------------------------------------------------- screenshot, real touches and keys
  private val dls = java.util.concurrent.CopyOnWriteArrayList<JSONObject>()
  private val ui = Handler(Looper.getMainLooper())
  private val shotExec = java.util.concurrent.Executors.newSingleThreadExecutor()
  private fun dens(): Float = ctx.resources.displayMetrics.density

  private fun visibleWeb(req: Long): WebView? {
    val w = web
    if (w == null) { reply(req, false, "Il browser non è aperto: usa prima browser_open."); return null }
    if (panel?.visibility != View.VISIBLE) applyMode() // laid out (behind the app when hidden), not shown
    if (w.width < 10 || w.height < 10) { reply(req, false, "Il browser non è visibile"); return null }
    return w
  }

  @JavascriptInterface
  fun shot(req: Long, arg: String) {
    ui.post {
      val w = visibleWeb(req) ?: return@post
      try {
        val d = dens()
        val cssW = w.width / d
        val cssH = w.height / d
        val bmp = Bitmap.createBitmap(w.width, w.height, Bitmap.Config.ARGB_8888)
        val c = Canvas(bmp)
        c.translate(-w.scrollX.toFloat(), -w.scrollY.toFloat())
        w.draw(c)
        val tw = minOf(w.width.toFloat(), arg.toFloatOrNull() ?: 1280f).toInt().coerceAtLeast(1)
        val th = maxOf(1, (cssH * tw / cssW).toInt())
        shotExec.execute {
          var sc: Bitmap? = null
          try {
            sc = Bitmap.createScaledBitmap(bmp, tw, th, true)
            val bos = ByteArrayOutputStream()
            sc.compress(Bitmap.CompressFormat.JPEG, 75, bos)
            val b64 = Base64.encodeToString(bos.toByteArray(), Base64.NO_WRAP)
            reply(req, true, JSONObject().put("img", "data:image/jpeg;base64,$b64").put("w", tw).put("h", th).put("cssW", cssW.toDouble()).toString())
          } catch (e: Exception) {
            reply(req, false, e.message ?: "foto non riuscita")
          } finally {
            if (sc != null && sc !== bmp) sc.recycle()
            bmp.recycle()
          }
        }
      } catch (e: Exception) {
        reply(req, false, e.message ?: "foto non riuscita")
      }
    }
  }

  private fun touch(w: WebView, action: Int, x: Float, y: Float, down: Long) {
    val ev = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, x, y, 0)
    ev.source = InputDevice.SOURCE_TOUCHSCREEN
    val writing = appView?.hasFocus() == true
    w.dispatchTouchEvent(ev)
    ev.recycle()
    if (!userShown && writing && appView?.hasFocus() == false) appView.requestFocus()
  }

  /** A finger from (x1,y1) to (x2,y2) in px, slowly (no fling), then `done`. */
  private fun swipe(w: WebView, x1: Float, y1: Float, x2: Float, y2: Float, steps: Int, done: () -> Unit) {
    val down = SystemClock.uptimeMillis()
    touch(w, MotionEvent.ACTION_DOWN, x1, y1, down)
    for (i in 1..steps) {
      ui.postDelayed({
        val t = i.toFloat() / steps
        touch(w, MotionEvent.ACTION_MOVE, x1 + (x2 - x1) * t, y1 + (y2 - y1) * t, down)
        if (i == steps) ui.postDelayed({ touch(w, MotionEvent.ACTION_UP, x2, y2, down); done() }, 120)
      }, (i * 16).toLong())
    }
  }

  @JavascriptInterface
  fun click(req: Long, arg: String) {
    ui.post {
      val w = visibleWeb(req) ?: return@post
      val a = try { JSONObject(arg) } catch (e: Exception) { JSONObject() }
      val d = dens()
      val x = a.optDouble("x", 0.0).toFloat() * d
      val y = a.optDouble("y", 0.0).toFloat() * d
      val count = a.optInt("count", 1)
      val long = a.optInt("button", 1) == 3
      val down = SystemClock.uptimeMillis()
      touch(w, MotionEvent.ACTION_DOWN, x, y, down)
      ui.postDelayed({
        touch(w, MotionEvent.ACTION_UP, x, y, down)
        if (count >= 2) {
          ui.postDelayed({
            val d2 = SystemClock.uptimeMillis()
            touch(w, MotionEvent.ACTION_DOWN, x, y, d2)
            ui.postDelayed({ touch(w, MotionEvent.ACTION_UP, x, y, d2); reply(req, true, "ok") }, 60)
          }, 90)
        } else reply(req, true, "ok")
      }, if (long) 700L else 60L)
    }
  }

  @JavascriptInterface
  fun drag(req: Long, arg: String) {
    ui.post {
      val w = visibleWeb(req) ?: return@post
      val a = try { JSONObject(arg) } catch (e: Exception) { JSONObject() }
      val d = dens()
      swipe(w, a.optDouble("x1").toFloat() * d, a.optDouble("y1").toFloat() * d, a.optDouble("x2").toFloat() * d, a.optDouble("y2").toFloat() * d, 24) { reply(req, true, "ok") }
    }
  }

  @JavascriptInterface
  fun scroll(req: Long, arg: String) {
    ui.post {
      val w = visibleWeb(req) ?: return@post
      val a = try { JSONObject(arg) } catch (e: Exception) { JSONObject() }
      val d = dens()
      val x = a.optDouble("x", w.width / d / 2.0).toFloat() * d
      val rawDy = a.optDouble("dy", 0.0)
      if (!rawDy.isFinite()) { reply(req, true, "ok"); return@post }
      val span = maxOf(w.height * 0.7f, 100f)
      var left = (rawDy.toFloat() * d).coerceIn(-span * 20f, span * 20f)
      fun next() {
        if (kotlin.math.abs(left) < 4f) { reply(req, true, "ok"); return }
        val step = left.coerceIn(-span, span)
        left -= step
        val y1 = w.height / 2f + step / 2f
        swipe(w, x, y1, x, y1 - step, 18) { ui.postDelayed({ next() }, 60) }
      }
      next()
    }
  }

  @JavascriptInterface
  fun key(req: Long, arg: String) {
    ui.post {
      val w = visibleWeb(req) ?: return@post
      val spec = try { JSONObject(arg).optString("key") } catch (e: Exception) { arg }
      val parts = spec.split("+").map { it.trim() }.filter { it.isNotEmpty() }
      if (parts.isEmpty()) { reply(req, false, "Tasto mancante"); return@post }
      var meta = 0
      for (m in parts.dropLast(1)) meta = meta or when (m.lowercase()) {
        "shift" -> KeyEvent.META_SHIFT_ON
        "ctrl", "control", "cmd", "meta" -> KeyEvent.META_CTRL_ON
        "alt" -> KeyEvent.META_ALT_ON
        else -> 0
      }
      val k = parts.last()
      val code = when (k.lowercase()) {
        "enter", "return", "invio" -> KeyEvent.KEYCODE_ENTER
        "tab" -> KeyEvent.KEYCODE_TAB
        "esc", "escape" -> KeyEvent.KEYCODE_ESCAPE
        "backspace" -> KeyEvent.KEYCODE_DEL
        "delete", "canc" -> KeyEvent.KEYCODE_FORWARD_DEL
        "up", "arrowup" -> KeyEvent.KEYCODE_DPAD_UP
        "down", "arrowdown" -> KeyEvent.KEYCODE_DPAD_DOWN
        "left", "arrowleft" -> KeyEvent.KEYCODE_DPAD_LEFT
        "right", "arrowright" -> KeyEvent.KEYCODE_DPAD_RIGHT
        "pageup" -> KeyEvent.KEYCODE_PAGE_UP
        "pagedown" -> KeyEvent.KEYCODE_PAGE_DOWN
        "home" -> KeyEvent.KEYCODE_MOVE_HOME
        "end" -> KeyEvent.KEYCODE_MOVE_END
        "space", "spazio" -> KeyEvent.KEYCODE_SPACE
        else -> if (k.length == 1 && k[0].isLetter()) KeyEvent.keyCodeFromString("KEYCODE_" + k.uppercase()) else KeyEvent.KEYCODE_UNKNOWN
      }
      if (code != KeyEvent.KEYCODE_UNKNOWN) {
        val t = SystemClock.uptimeMillis()
        w.dispatchKeyEvent(KeyEvent(t, t, KeyEvent.ACTION_DOWN, code, 0, meta))
        w.dispatchKeyEvent(KeyEvent(t, SystemClock.uptimeMillis(), KeyEvent.ACTION_UP, code, 0, meta))
        reply(req, true, "ok")
      } else {
        val evs = KeyCharacterMap.load(KeyCharacterMap.VIRTUAL_KEYBOARD).getEvents(k.toCharArray())
        if (evs == null) { reply(req, false, "Tasto sconosciuto: $k"); return@post }
        for (e in evs) w.dispatchKeyEvent(e)
        reply(req, true, "ok")
      }
    }
  }

  @JavascriptInterface
  fun downloads(req: Long, arg: String) {
    val dm = ctx.getSystemService(Context.DOWNLOAD_SERVICE) as DownloadManager
    val arr = JSONArray()
    for (d in dls) {
      var ok = d.optBoolean("ok")
      var done = ok || d.has("error")
      var path = d.optString("path")
      val id = d.optLong("id", -1L)
      if (id >= 0) {
        try {
          dm.query(DownloadManager.Query().setFilterById(id))?.use { c ->
            if (c.moveToFirst()) {
              val st = c.getInt(c.getColumnIndexOrThrow(DownloadManager.COLUMN_STATUS))
              done = st == DownloadManager.STATUS_SUCCESSFUL || st == DownloadManager.STATUS_FAILED
              ok = st == DownloadManager.STATUS_SUCCESSFUL
              // with a file of the same name there already, Android gives it another one
              val at = c.getColumnIndex(DownloadManager.COLUMN_LOCAL_URI).takeIf { it >= 0 }?.let { c.getString(it) }
              android.net.Uri.parse(at ?: "").path?.takeIf { it.isNotEmpty() && at!!.startsWith("file:") }?.let { path = it }
            }
          }
        } catch (e: Exception) {}
      }
      arr.put(JSONObject().put("url", d.optString("url")).put("path", path).put("done", done).put("ok", ok))
    }
    reply(req, true, arr.toString())
  }

  // the size a page is tried at, in its own points (null: as big as the screen)
  private var trial: Pair<Int, Int>? = null

  /** The page as on a tablet or on a computer: really that big, drawn smaller to fit. */
  @JavascriptInterface
  fun view(req: Long, kind: String) {
    ui.post {
      trial = when (kind) { "tablet" -> 820 to 1180; "desktop" -> 1280 to 800; else -> null }
      fit()
      ui.postDelayed({ reply(req, true, "ok") }, 60) // once it is laid out
    }
  }

  private fun fit() {
    val w = web ?: return
    val t = trial
    val whole = ViewGroup.LayoutParams.MATCH_PARENT
    val room = (cardView?.width ?: 0).takeIf { it > 0 } ?: ctx.resources.displayMetrics.widthPixels
    val k = if (t == null) 1f else minOf(1f, room.toFloat() / dp(t.first))
    w.pivotX = 0f
    w.pivotY = 0f
    w.scaleX = k
    w.scaleY = k
    w.layoutParams = FrameLayout.LayoutParams(t?.let { dp(it.first) } ?: whole, t?.let { dp(it.second) } ?: whole, Gravity.TOP or Gravity.START)
  }

  @JavascriptInterface
  fun show(visible: Boolean) {
    ui.post {
      userShown = visible
      if (visible) ensure()
      applyMode()
    }
  }

  /** The app tells whether the agent is browsing now (orange dot) or the browser is idle. */
  @JavascriptInterface
  fun setBusy(isBusy: Boolean) {
    busy = isBusy
    ui.post {
      applyTheme()
      if (isBusy) wake() else { ui.removeCallbacks(rest); ui.postDelayed(rest, 1200) }
    }
  }

  /** Light or dark theme of the app. */
  @JavascriptInterface
  fun setTheme(isDark: Boolean) {
    dark = isDark
    ui.post { applyTheme() }
  }

  /** The work of the bot is over: the page, and the memory it took, go away. */
  fun end() {
    userShown = false
    ui.removeCallbacksAndMessages(null)
    dls.clear()
    shotExec.shutdown()
    ui.post {
      (panel?.parent as? ViewGroup)?.removeView(panel)
      panel = null
      web?.apply { stopLoading(); loadUrl("about:blank"); onPause(); destroy() }
      web = null
    }
  }

  /** Back button while the browser is in front: the page before, as in any browser; with none it goes behind (true = handled). */
  fun hideIfShown(): Boolean {
    if (!userShown || panel == null) return false
    if (writeView?.visibility == View.VISIBLE) { write(false); return true }
    if (web?.canGoBack() == true) { web?.goBack(); return true }
    userShown = false
    applyMode()
    return true
  }
}

/** The voice of the phone (TextToSpeech): one sentence at a time. */
object Speaker {
  private var tts: android.speech.tts.TextToSpeech? = null
  @Volatile private var ready = 0 // 1 = it speaks, -1 = there is none
  private val before = ArrayList<Triple<String, String, String>>()

  @Synchronized
  fun say(ctx: android.content.Context, id: String, text: String, lang: String): String {
    if (ready < 0) { ready = 0; tts = null } // maybe the user has installed one meanwhile
    val t = tts
    if (t == null) {
      before.add(Triple(id, text, lang))
      tts = android.speech.tts.TextToSpeech(ctx) { status -> begun(status == android.speech.tts.TextToSpeech.SUCCESS) }
      return "ok"
    }
    if (ready == 0) { before.add(Triple(id, text, lang)); return "ok" }
    return if (speak(t, id, text, lang)) "ok" else "no"
  }

  @Synchronized
  private fun begun(ok: Boolean) {
    ready = if (ok) 1 else -1
    val t = tts
    if (ok && t != null) {
      t.setAudioAttributes(
        android.media.AudioAttributes.Builder().setUsage(android.media.AudioAttributes.USAGE_ASSISTANT).setContentType(android.media.AudioAttributes.CONTENT_TYPE_SPEECH).build(),
      )
      t.setOnUtteranceProgressListener(object : android.speech.tts.UtteranceProgressListener() {
        override fun onStart(id: String) {}
        override fun onDone(id: String) = over(id, true)
        @Deprecated("Deprecated in Java")
        override fun onError(id: String) = over(id, false)
        override fun onError(id: String, code: Int) = over(id, false)
      })
    }
    val l = ArrayList(before)
    before.clear()
    for ((id, text, lang) in l) if (!ok || t == null || !speak(t, id, text, lang)) over(id, false)
  }

  private fun speak(t: android.speech.tts.TextToSpeech, id: String, text: String, lang: String): Boolean {
    val l = java.util.Locale.forLanguageTag(lang)
    if (t.isLanguageAvailable(l) < android.speech.tts.TextToSpeech.LANG_AVAILABLE) return false
    if (t.voice?.locale?.language != l.language) t.language = l
    return t.speak(text.take(android.speech.tts.TextToSpeech.getMaxSpeechInputLength() - 1), android.speech.tts.TextToSpeech.QUEUE_ADD, null, id) == android.speech.tts.TextToSpeech.SUCCESS
  }

  private fun over(id: String, ok: Boolean) = Page.run("window.onSpoken&&window.onSpoken(${org.json.JSONObject.quote(id)},$ok)")

  @Synchronized
  fun hush() { before.clear(); try { tts?.stop() } catch (_: Exception) {} }
}

/**
 * Native 16 kHz mono 16-bit PCM microphone capture for local TinyASR dictation.
 * Audio stays strictly on-device and is sent in ~320 ms base64 PCM chunks to the page.
 */
object VoiceRecorder {
  const val PERM_CODE = 4713
  private const val RATE = 16000
  private const val CHUNK_BYTES = 5120 * 2 // 320 ms of 16 kHz mono PCM16

  @Volatile private var running = false
  private var rec: android.media.AudioRecord? = null
  private var worker: Thread? = null

  @Synchronized
  fun start(activity: Activity, talk: Boolean = false): String {
    if (ContextCompat.checkSelfPermission(activity, Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
      activity.runOnUiThread {
        ActivityCompat.requestPermissions(activity, arrayOf(Manifest.permission.RECORD_AUDIO), PERM_CODE)
      }
      return "ask"
    }
    stop()
    val minBuf = android.media.AudioRecord.getMinBufferSize(
      RATE,
      android.media.AudioFormat.CHANNEL_IN_MONO,
      android.media.AudioFormat.ENCODING_PCM_16BIT,
    )
    if (minBuf <= 0) return "err:Microfono non disponibile su questo dispositivo."
    val bufSize = maxOf(minBuf * 2, CHUNK_BYTES * 2)
    val audio = try {
      android.media.AudioRecord(
        if (talk) android.media.MediaRecorder.AudioSource.VOICE_COMMUNICATION else android.media.MediaRecorder.AudioSource.VOICE_RECOGNITION,
        RATE,
        android.media.AudioFormat.CHANNEL_IN_MONO,
        android.media.AudioFormat.ENCODING_PCM_16BIT,
        bufSize,
      )
    } catch (e: SecurityException) {
      return "err:Permesso microfono negato."
    } catch (e: Exception) {
      return "err:${e.message ?: "Errore microfono"}"
    }
    if (audio.state != android.media.AudioRecord.STATE_INITIALIZED) {
      try { audio.release() } catch (_: Exception) {}
      return "err:Impossibile inizializzare il microfono."
    }
    val echo = if (talk && android.media.audiofx.AcousticEchoCanceler.isAvailable()) {
      try { android.media.audiofx.AcousticEchoCanceler.create(audio.audioSessionId)?.also { it.enabled = true } } catch (_: Exception) { null }
    } else null
    rec = audio
    running = true
    try {
      audio.startRecording()
    } catch (e: Exception) {
      running = false
      rec = null
      try { echo?.release() } catch (_: Exception) {}
      try { audio.release() } catch (_: Exception) {}
      return "err:${e.message ?: "Impossibile avviare la registrazione"}"
    }
    worker = Thread({
      val buf = ByteArray(CHUNK_BYTES)
      try {
        while (running) {
          var got = 0
          while (running && got < CHUNK_BYTES) {
            val n = audio.read(buf, got, CHUNK_BYTES - got)
            if (n <= 0) break
            got += n
          }
          if (got >= 2) {
            val even = got - (got % 2)
            val b64 = android.util.Base64.encodeToString(buf, 0, even, android.util.Base64.NO_WRAP)
            Page.run("window.onVoiceChunk&&window.onVoiceChunk('$b64')")
          }
        }
      } catch (_: Exception) {
      } finally {
        try { audio.stop() } catch (_: Exception) {}
        try { echo?.release() } catch (_: Exception) {}
        try { audio.release() } catch (_: Exception) {}
      }
    }, "daemon-voice").also { it.start() }
    return "ok"
  }

  @Synchronized
  fun stop() {
    running = false
    val r = rec
    rec = null
    try { r?.stop() } catch (_: Exception) {}
    val w = worker
    worker = null
    if (w != null && w !== Thread.currentThread()) {
      try { w.join(600) } catch (_: Exception) {}
    }
  }
}

package com.colabaiserver.rust

import android.Manifest
import android.animation.ValueAnimator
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
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsAnimationCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import java.io.File
import android.annotation.SuppressLint
import android.view.Gravity
import android.view.ViewGroup
import android.view.animation.PathInterpolator
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import android.webkit.WebViewClient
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
  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge(
      statusBarStyle = SystemBarStyle.dark(Color.parseColor("#1d1a19")),
      navigationBarStyle = SystemBarStyle.dark(Color.parseColor("#1d1a19")),
    )
    super.onCreate(savedInstanceState)

    val root: View = findViewById(android.R.id.content)
    root.setBackgroundColor(Color.parseColor("#1d1a19"))
    // The keyboard slides the page (and the message box) up and down with it, frame by frame, instead of a jump:
    // while the IME animation runs its progress sets the bottom padding; the final insets apply when it ends.
    val barTypes = WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
    val imeType = WindowInsetsCompat.Type.ime()
    var imeAnimating = false
    fun applyInsets(v: View, insets: WindowInsetsCompat) {
      val bars = insets.getInsets(barTypes)
      val ime = insets.getInsets(imeType)
      v.setPadding(bars.left, bars.top, bars.right, maxOf(bars.bottom, ime.bottom))
    }
    ViewCompat.setOnApplyWindowInsetsListener(root) { v, insets ->
      if (!imeAnimating) applyInsets(v, insets)
      insets
    }
    ViewCompat.setWindowInsetsAnimationCallback(
      root,
      object : WindowInsetsAnimationCompat.Callback(DISPATCH_MODE_STOP) {
        override fun onPrepare(animation: WindowInsetsAnimationCompat) {
          if (animation.typeMask and imeType != 0) imeAnimating = true
        }
        override fun onProgress(
          insets: WindowInsetsCompat,
          runningAnimations: MutableList<WindowInsetsAnimationCompat>,
        ): WindowInsetsCompat {
          if (imeAnimating) applyInsets(root, insets)
          return insets
        }
        override fun onEnd(animation: WindowInsetsAnimationCompat) {
          if (animation.typeMask and imeType != 0) {
            imeAnimating = false
            ViewCompat.requestApplyInsets(root)
          }
        }
      },
    )
    ViewCompat.requestApplyInsets(root)
    preferHighRefresh()
    if (savedInstanceState == null) ShareInbox.receive(this, intent)
  }

  // the app is already open: something was shared with it
  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    ShareInbox.receive(this, intent)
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
    }
  }

  override fun onResume() {
    super.onResume()
    preferHighRefresh() // the display may have changed (external screen, power saving turned off)
  }

  private fun preferHighRefresh() = applyRefreshMode(this)

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    // the page's viewport tag is followed (interface size in the Settings scales the page like a browser zoom);
    // with the default tag ("width=device-width, scale 1") nothing changes
    webView.settings.useWideViewPort = true
    webView.settings.loadWithOverviewMode = false
    Page.web = java.lang.ref.WeakReference(webView)
    webView.addJavascriptInterface(FileBridge(this), "AndroidFileBridge")
    webView.addJavascriptInterface(PowerBridge(this), "AndroidPowerBridge")
    val browser = AgentBrowserBridge(this, webView)
    webView.addJavascriptInterface(browser, "AndroidAgentBrowser")
    // Back while the agent's browser is in front: hide it (it keeps working behind the app)
    onBackPressedDispatcher.addCallback(this, object : androidx.activity.OnBackPressedCallback(true) {
      override fun handleOnBackPressed() {
        if (browser.hideIfShown()) return
        isEnabled = false
        onBackPressedDispatcher.onBackPressed()
        isEnabled = true
      }
    })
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
  private var busy = false
  private var askedNotif = false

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
        ctx.startService(Intent(ctx, KeepAliveService::class.java).setAction(KeepAliveService.ACTION_STOP))
      }
      "ok"
    } catch (e: Exception) {
      "err:" + (e.message ?: e.javaClass.simpleName)
    }
  }

  @JavascriptInterface
  fun setTheme(theme: String): String = setThemeColor(theme, "", 0)

  /** The agent waits for a yes / no and the app is not in front. */
  @JavascriptInterface
  fun askPermission(id: String, label: String) = PermissionNotice.show(activity.applicationContext, id, label.take(300))

  /** A question of the agent (a JSON list of suggested answers), to answer from the notification. */
  @JavascriptInterface
  fun askQuestion(id: String, label: String, options: String) {
    val l = try { JSONArray(options) } catch (_: Exception) { JSONArray() }
    PermissionNotice.show(activity.applicationContext, id, label.take(300), (0 until minOf(l.length(), 4)).map { l.optString(it).take(80) })
  }

  @JavascriptInterface
  fun clearPermission(id: String) = PermissionNotice.clear(activity.applicationContext, id)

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

  private var barsColor = Color.parseColor("#1d1a19") // the colour of onCreate
  private var barsFade: ValueAnimator? = null

  /** Bars and the camera cut-out get the page's own background colour (no frame around the app), in `ms`
   *  milliseconds: same length and curve (CSS "ease") as the page's own cross-fade. */
  @JavascriptInterface
  fun setThemeColor(theme: String, color: String, ms: Int): String {
    val light = theme == "light"
    val to = try { Color.parseColor(color) } catch (_: Exception) { Color.parseColor(if (light) "#e9e9e9" else "#1d1a19") }
    activity.runOnUiThread {
      barsFade?.cancel()
      val from = barsColor
      if (ms <= 0 || from == to) {
        paintBars(to)
        barIcons(light)
        return@runOnUiThread
      }
      var icons = false
      barsFade = ValueAnimator.ofFloat(0f, 1f).apply {
        duration = ms.toLong()
        interpolator = PathInterpolator(0.25f, 0.1f, 0.25f, 1f)
        addUpdateListener {
          val f = it.animatedValue as Float
          // plain mix of the values, as the page does (ArgbEvaluator would give other colours half-way)
          fun mix(a: Int, b: Int) = Math.round(a + (b - a) * f)
          paintBars(Color.rgb(mix(Color.red(from), Color.red(to)), mix(Color.green(from), Color.green(to)), mix(Color.blue(from), Color.blue(to))))
          if (!icons && f >= 0.5f) { icons = true; barIcons(light) }
        }
        start()
      }
    }
    return "ok"
  }

  private fun paintBars(c: Int) {
    barsColor = c
    activity.findViewById<View>(android.R.id.content).setBackgroundColor(c)
    @Suppress("DEPRECATION")
    run {
      activity.window.statusBarColor = c
      activity.window.navigationBarColor = c
    }
  }

  /** Clock, battery and gesture line: dark on a light bar, light on a dark one. */
  private fun barIcons(light: Boolean) {
    WindowInsetsControllerCompat(activity.window, activity.findViewById(android.R.id.content)).apply {
      isAppearanceLightStatusBars = light
      isAppearanceLightNavigationBars = light
    }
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
      File(activity.filesDir, "workspace"),
      File(activity.filesDir, "gallery"),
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
      activity.runOnUiThread { activity.startActivity(chooser) }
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
      activity.runOnUiThread { activity.startActivity(Intent.createChooser(send, "Condividi ${target.name}")) }
      "ok"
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
        val out = resolver.openOutputStream(uri) ?: return "err:Impossibile scrivere in Download"
        out.use { o -> src.inputStream().use { it.copyTo(o) } }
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
        val out = resolver.openOutputStream(uri) ?: return "err:Impossibile scrivere il file"
        out.use { o -> src.inputStream().use { it.copyTo(o) } }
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
 */
class AgentBrowserBridge(private val activity: Activity, private val appView: WebView) {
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
        if (f.exists()) blocked = f.readLines().filter { it.isNotBlank() }.toHashSet()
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
  private var cardView: FrameLayout? = null
  // the browser is on screen only when the user asks (globe button); the agent works on it while it is
  // hidden: then it stays full size *behind* the app (screenshots and touches need a laid-out page)
  @Volatile private var userShown = false
  @Volatile private var busy = false
  @Volatile private var dark = true

  private fun dp(n: Int): Int = (n * dens()).toInt()
  private fun col(hex: String) = Color.parseColor(hex)
  private fun round(color: Int, radius: Int) = android.graphics.drawable.GradientDrawable().apply { setColor(color); cornerRadius = dp(radius).toFloat() }

  /** Colours of the app theme (Blockit style): canvas, tiles, selected, orange, text, muted. */
  private fun applyTheme() {
    val canvas = col(if (dark) "#1d1a19" else "#e9e9e9")
    val tile = col(if (dark) "#2b2726" else "#ffffff")
    val sel = col(if (dark) "#bfb3af" else "#4a4545")
    val onSel = col(if (dark) "#1d1a19" else "#ffffff")
    val text = col(if (dark) "#f3ece8" else "#1d1a19")
    val muted = col(if (dark) "#a39893" else "#7a7372")
    val orange = col(if (dark) "#f2a48c" else "#f4511e")
    panel?.setBackgroundColor(canvas)
    headView?.background = round(tile, 18)
    cardView?.background = round(tile, 18)
    titleView?.setTextColor(text)
    hostView?.setTextColor(muted)
    hideBtn?.background = round(sel, 12)
    hideBtn?.setTextColor(onSel)
    dotView?.background = android.graphics.drawable.GradientDrawable().apply {
      shape = android.graphics.drawable.GradientDrawable.OVAL
      setColor(if (busy) orange else muted)
    }
    hostView?.text = (if (busy) "L'agente sta navigando · " else "In pausa · ") + (web?.url?.let { android.net.Uri.parse(it).host } ?: "")
  }

  /** Front (user wants to see it) or behind the app (hidden, still usable by the agent). */
  private fun applyMode() {
    val p = panel ?: return
    p.visibility = View.VISIBLE
    p.z = if (userShown) 10f else -10f
    p.importantForAccessibility = if (userShown) View.IMPORTANT_FOR_ACCESSIBILITY_AUTO else View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
    p.isClickable = userShown
    val js = "window.__abShown && window.__abShown(" + userShown + ")"
    appView.evaluateJavascript(js, null)
  }

  private fun reply(req: Long, ok: Boolean, data: String) {
    val js = "window.__abDone && window.__abDone(" + req + "," + ok + "," + JSONObject.quote(data) + ")"
    activity.runOnUiThread { appView.evaluateJavascript(js, null) }
  }

  @SuppressLint("SetJavaScriptEnabled")
  private fun ensure(): WebView {
    web?.let { return it }
    val root = activity.findViewById<FrameLayout>(android.R.id.content)
    val box = LinearLayout(activity).apply {
      orientation = LinearLayout.VERTICAL
      setPadding(dp(10), dp(8), dp(10), dp(10))
    }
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
    bar.addView(texts, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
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
    bar.addView(close)
    // the page sits in a rounded tile like the rest of the app
    val card = FrameLayout(activity).apply {
      clipToOutline = true
      outlineProvider = android.view.ViewOutlineProvider.BACKGROUND
    }
    val w = WebView(activity)
    w.settings.javaScriptEnabled = true
    w.settings.domStorageEnabled = true
    w.settings.allowFileAccess = true
    w.settings.mixedContentMode = WebSettings.MIXED_CONTENT_COMPATIBILITY_MODE
    w.webViewClient = object : WebViewClient() {
      override fun onPageFinished(view: WebView?, url: String?) { t.text = view?.title?.takeIf { it.isNotBlank() } ?: url ?: ""; applyTheme() }
      override fun shouldInterceptRequest(view: WebView?, request: android.webkit.WebResourceRequest?): android.webkit.WebResourceResponse? {
        if (request != null && isBlocked(request.url?.host)) {
          return android.webkit.WebResourceResponse("text/plain", "utf-8", java.io.ByteArrayInputStream(ByteArray(0)))
        }
        return super.shouldInterceptRequest(view, request)
      }
    }
    // files the page downloads go to the public Download folder; the agent asks for them with downloads()
    w.setDownloadListener { url, ua, cd, mime, _ ->
      try {
        val name = URLUtil.guessFileName(url, cd, mime)
        val req = DownloadManager.Request(android.net.Uri.parse(url))
        if (!mime.isNullOrEmpty()) req.setMimeType(mime)
        CookieManager.getInstance().getCookie(url)?.let { req.addRequestHeader("Cookie", it) }
        if (!ua.isNullOrEmpty()) req.addRequestHeader("User-Agent", ua)
        req.setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED)
        req.setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, name)
        val dm = activity.getSystemService(Context.DOWNLOAD_SERVICE) as DownloadManager
        val id = dm.enqueue(req)
        val path = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), name).absolutePath
        dls.add(JSONObject().put("id", id).put("url", url).put("path", path))
      } catch (e: Exception) {
        dls.add(JSONObject().put("id", -1L).put("url", url).put("path", "").put("error", e.message ?: "errore"))
      }
    }
    card.addView(w, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
    box.addView(bar, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
    box.addView(card, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f).apply { topMargin = dp(8) })
    root.addView(box, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
    panel = box
    web = w
    titleView = t
    hostView = host
    dotView = dot
    headView = bar
    hideBtn = close
    cardView = card
    applyTheme()
    applyMode()
    return w
  }

  @JavascriptInterface
  fun open(req: Long, url: String) {
    activity.runOnUiThread {
      try {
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
    activity.runOnUiThread {
      val w = web
      if (w == null) { reply(req, false, "Il browser non è aperto: usa prima browser_open."); return@runOnUiThread }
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
  private fun dens(): Float = activity.resources.displayMetrics.density

  private fun visibleWeb(req: Long): WebView? {
    val w = web
    if (w == null) { reply(req, false, "Il browser non è aperto: usa prima browser_open."); return null }
    if (panel?.visibility != View.VISIBLE) applyMode() // laid out (behind the app when hidden), not shown
    if (w.width < 10 || w.height < 10) { reply(req, false, "Il browser non è visibile"); return null }
    return w
  }

  @JavascriptInterface
  fun shot(req: Long, arg: String) {
    activity.runOnUiThread {
      val w = visibleWeb(req) ?: return@runOnUiThread
      try {
        val d = dens()
        val cssW = w.width / d
        val cssH = w.height / d
        val maxW = arg.toFloatOrNull() ?: 1280f
        val bmp = Bitmap.createBitmap(w.width, w.height, Bitmap.Config.ARGB_8888)
        val c = Canvas(bmp)
        c.translate(-w.scrollX.toFloat(), -w.scrollY.toFloat())
        w.draw(c)
        val k = minOf(1f, maxW / cssW)
        val tw = maxOf(1, (cssW * k).toInt())
        val th = maxOf(1, (cssH * k).toInt())
        val sc = Bitmap.createScaledBitmap(bmp, tw, th, true)
        val bos = ByteArrayOutputStream()
        sc.compress(Bitmap.CompressFormat.JPEG, 75, bos)
        val b64 = Base64.encodeToString(bos.toByteArray(), Base64.NO_WRAP)
        reply(req, true, JSONObject().put("img", "data:image/jpeg;base64,$b64").put("w", tw).put("h", th).put("cssW", cssW.toDouble()).toString())
      } catch (e: Exception) {
        reply(req, false, e.message ?: "foto non riuscita")
      }
    }
  }

  private fun touch(w: WebView, action: Int, x: Float, y: Float, down: Long) {
    val ev = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, x, y, 0)
    ev.source = InputDevice.SOURCE_TOUCHSCREEN
    w.dispatchTouchEvent(ev)
    ev.recycle()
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
    activity.runOnUiThread {
      val w = visibleWeb(req) ?: return@runOnUiThread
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
    activity.runOnUiThread {
      val w = visibleWeb(req) ?: return@runOnUiThread
      val a = try { JSONObject(arg) } catch (e: Exception) { JSONObject() }
      val d = dens()
      swipe(w, a.optDouble("x1").toFloat() * d, a.optDouble("y1").toFloat() * d, a.optDouble("x2").toFloat() * d, a.optDouble("y2").toFloat() * d, 24) { reply(req, true, "ok") }
    }
  }

  @JavascriptInterface
  fun scroll(req: Long, arg: String) {
    activity.runOnUiThread {
      val w = visibleWeb(req) ?: return@runOnUiThread
      val a = try { JSONObject(arg) } catch (e: Exception) { JSONObject() }
      val d = dens()
      val x = a.optDouble("x", w.width / d / 2.0).toFloat() * d
      var left = a.optDouble("dy", 0.0).toFloat() * d
      val span = w.height * 0.7f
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
    activity.runOnUiThread {
      val w = visibleWeb(req) ?: return@runOnUiThread
      val spec = try { JSONObject(arg).optString("key") } catch (e: Exception) { arg }
      val parts = spec.split("+").map { it.trim() }.filter { it.isNotEmpty() }
      if (parts.isEmpty()) { reply(req, false, "Tasto mancante"); return@runOnUiThread }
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
        if (evs == null) { reply(req, false, "Tasto sconosciuto: $k"); return@runOnUiThread }
        for (e in evs) w.dispatchKeyEvent(e)
        reply(req, true, "ok")
      }
    }
  }

  @JavascriptInterface
  fun downloads(req: Long, arg: String) {
    val dm = activity.getSystemService(Context.DOWNLOAD_SERVICE) as DownloadManager
    val arr = JSONArray()
    for (d in dls) {
      var done = d.has("error")
      var ok = false
      val id = d.optLong("id", -1L)
      if (id >= 0) {
        try {
          dm.query(DownloadManager.Query().setFilterById(id))?.use { c ->
            if (c.moveToFirst()) {
              val st = c.getInt(c.getColumnIndexOrThrow(DownloadManager.COLUMN_STATUS))
              done = st == DownloadManager.STATUS_SUCCESSFUL || st == DownloadManager.STATUS_FAILED
              ok = st == DownloadManager.STATUS_SUCCESSFUL
            }
          }
        } catch (e: Exception) {}
      }
      arr.put(JSONObject().put("url", d.optString("url")).put("path", d.optString("path")).put("done", done).put("ok", ok))
    }
    reply(req, true, arr.toString())
  }

  @JavascriptInterface
  fun show(visible: Boolean) {
    activity.runOnUiThread {
      userShown = visible
      if (visible) ensure()
      applyMode()
    }
  }

  /** The app tells whether the agent is browsing now (orange dot) or the browser is idle. */
  @JavascriptInterface
  fun setBusy(isBusy: Boolean) {
    busy = isBusy
    activity.runOnUiThread { applyTheme() }
  }

  /** Light or dark theme of the app. */
  @JavascriptInterface
  fun setTheme(isDark: Boolean) {
    dark = isDark
    activity.runOnUiThread { applyTheme() }
  }

  /** Back button while the browser is in front: hide it (true = handled). */
  fun hideIfShown(): Boolean {
    if (!userShown || panel == null) return false
    userShown = false
    applyMode()
    return true
  }
}

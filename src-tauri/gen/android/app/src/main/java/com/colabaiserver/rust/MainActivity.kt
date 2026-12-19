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
import android.widget.Button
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
      statusBarStyle = SystemBarStyle.dark(Color.parseColor("#262624")),
      navigationBarStyle = SystemBarStyle.dark(Color.parseColor("#262624")),
    )
    super.onCreate(savedInstanceState)

    val root: View = findViewById(android.R.id.content)
    root.setBackgroundColor(Color.parseColor("#262624"))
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
  }

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    webView.addJavascriptInterface(FileBridge(this), "AndroidFileBridge")
    webView.addJavascriptInterface(PowerBridge(this), "AndroidPowerBridge")
    webView.addJavascriptInterface(AgentBrowserBridge(this, webView), "AndroidAgentBrowser")
  }
}

/** Lets the web UI keep the app alive (foreground service + locks) while work is in progress. */
class PowerBridge(private val activity: Activity) {
  private var busy = false
  private var askedNotif = false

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
  fun setTheme(theme: String): String {
    val light = theme == "light"
    val bg = Color.parseColor(if (light) "#faf9f5" else "#262624")
    activity.runOnUiThread {
      val root: View = activity.findViewById(android.R.id.content)
      root.setBackgroundColor(bg)
      @Suppress("DEPRECATION")
      run {
        activity.window.statusBarColor = bg
        activity.window.navigationBarColor = bg
      }
      WindowInsetsControllerCompat(activity.window, root).apply {
        isAppearanceLightStatusBars = light
        isAppearanceLightNavigationBars = light
      }
    }
    return "ok"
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
    ).map { it.canonicalPath + File.separator }
    return roots.any { canon.startsWith(it) }
  }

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
      setBackgroundColor(Color.parseColor("#1d1914"))
      isClickable = true
    }
    val bar = LinearLayout(activity).apply {
      orientation = LinearLayout.HORIZONTAL
      gravity = Gravity.CENTER_VERTICAL
      setPadding(24, 8, 8, 8)
    }
    val t = TextView(activity).apply {
      setTextColor(Color.parseColor("#f4eee5"))
      textSize = 13f
      maxLines = 1
      text = "Browser dell'agente"
    }
    bar.addView(t, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
    val close = Button(activity).apply {
      text = "Nascondi"
      setOnClickListener { box.visibility = View.GONE }
    }
    bar.addView(close)
    val w = WebView(activity)
    w.settings.javaScriptEnabled = true
    w.settings.domStorageEnabled = true
    w.settings.allowFileAccess = true
    w.settings.mixedContentMode = WebSettings.MIXED_CONTENT_COMPATIBILITY_MODE
    w.webViewClient = object : WebViewClient() {
      override fun onPageFinished(view: WebView?, url: String?) { t.text = view?.title ?: url ?: "" }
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
    box.addView(bar, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
    box.addView(w, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))
    root.addView(box, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
    panel = box
    web = w
    titleView = t
    return w
  }

  @JavascriptInterface
  fun open(req: Long, url: String) {
    activity.runOnUiThread {
      try {
        val w = ensure()
        panel?.visibility = View.VISIBLE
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
    if (panel?.visibility != View.VISIBLE) panel?.visibility = View.VISIBLE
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
      if (visible) ensure()
      panel?.visibility = if (visible) View.VISIBLE else View.GONE
    }
  }
}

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

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge(
      statusBarStyle = SystemBarStyle.dark(Color.parseColor("#262624")),
      navigationBarStyle = SystemBarStyle.dark(Color.parseColor("#262624")),
    )
    super.onCreate(savedInstanceState)

    val root: View = findViewById(android.R.id.content)
    root.setBackgroundColor(Color.parseColor("#262624"))
    ViewCompat.setOnApplyWindowInsetsListener(root) { v, insets ->
      val bars = insets.getInsets(
        WindowInsetsCompat.Type.systemBars()
          or WindowInsetsCompat.Type.displayCutout()
          or WindowInsetsCompat.Type.ime()
      )
      v.setPadding(bars.left, bars.top, bars.right, bars.bottom)
      insets
    }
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

  @JavascriptInterface
  fun show(visible: Boolean) {
    activity.runOnUiThread {
      if (visible) ensure()
      panel?.visibility = if (visible) View.VISIBLE else View.GONE
    }
  }
}

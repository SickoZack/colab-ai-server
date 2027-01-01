package com.colabaiserver.rust

import android.Manifest
import android.app.Activity
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import android.provider.Settings
import androidx.core.app.ActivityCompat
import androidx.core.app.NotificationCompat
import androidx.core.app.RemoteInput
import androidx.core.content.ContextCompat
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

/** "The agent needs a yes" as a notification with the two answers, or a question of the agent to answer from there, when
 *  the app is not in front. One for each question: more chats can ask at the same time. */
object PermissionNotice {
  private const val CHANNEL = "daemon_permission"
  private const val ID = 4720

  /** `choices`: the answers suggested for a question; null = it is a permission. `bot`: the one who asks is the bot, maybe on
   *  another device, and there may be no page to give the answer to. */
  fun show(ctx: Context, askId: String, label: String, choices: List<String>? = null, bot: JSONObject? = null) {
    val title = if (choices == null) "Prometio aspetta un permesso" else "Prometio ha una domanda"
    val nm = ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
    if (Build.VERSION.SDK_INT >= 26) {
      nm.createNotificationChannel(NotificationChannel(CHANNEL, "Permessi dell'agente", NotificationManager.IMPORTANCE_HIGH))
    }
    fun answer(allow: Boolean): PendingIntent = PendingIntent.getBroadcast(
      ctx, if (allow) 1 else 2,
      // the address tells the questions apart: extras alone do not, and the last one would answer for all
      Intent(ctx, PermissionReceiver::class.java).setData(Uri.fromParts("daemon", askId, null)).putExtra("id", askId).putExtra("allow", allow)
        .putExtra("device", bot?.optString("device")).putExtra("chat", bot?.optString("chat")),
      PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
    )
    // on the lock screen the phone must be unlocked first (Android 12+)
    fun action(title: String, allow: Boolean) = NotificationCompat.Action.Builder(0, title, answer(allow)).setAuthenticationRequired(true).build()
    // a chat of the computer opens at itself, everything else of the bot in its page
    val at = bot?.optString("open")?.ifEmpty { "bot" }
    val open = PendingIntent.getActivity(
      ctx, when (at) { null -> 3; "bot" -> 5; else -> 100 + (at.hashCode() and 0xffffff) },
      Intent(ctx, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP).apply { if (at != null) putExtra("open", at) },
      PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
    )
    val b = NotificationCompat.Builder(ctx, CHANNEL)
      .setSmallIcon(R.drawable.ic_stat_daemon)
      .setContentTitle(title)
      .setContentText(label)
      .setStyle(NotificationCompat.BigTextStyle().bigText(label))
      .setContentIntent(open)
      .setPriority(NotificationCompat.PRIORITY_HIGH)
      .setCategory(NotificationCompat.CATEGORY_REMINDER)
      .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
      .setPublicVersion(
        NotificationCompat.Builder(ctx, CHANNEL).setSmallIcon(R.drawable.ic_stat_daemon).setContentTitle(title).build(),
      )
    // before Android 12 the buttons would work without unlocking: there the notification only opens the app
    if (Build.VERSION.SDK_INT >= 31) {
      if (choices == null) {
        b.addAction(action("Consenti", true)).addAction(action("Rifiuta", false))
      } else {
        // the text written there is put in the intent by the system: it must be one that can change
        val reply = PendingIntent.getBroadcast(
          ctx, 4, Intent(ctx, PermissionReceiver::class.java).setData(Uri.fromParts("daemon", askId, null)).putExtra("id", askId)
            .putExtra("device", bot?.optString("device")).putExtra("chat", bot?.optString("chat")),
          PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE,
        )
        val input = RemoteInput.Builder("text").setLabel("Rispondi").setChoices(choices.toTypedArray()).build()
        b.addAction(NotificationCompat.Action.Builder(0, "Rispondi", reply).addRemoteInput(input).setAuthenticationRequired(true).build())
      }
    }
    nm.notify(askId, ID, b.build())
  }

  fun clear(ctx: Context, askId: String) {
    (ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager).cancel(askId, ID)
  }
}

class PermissionReceiver : BroadcastReceiver() {
  override fun onReceive(context: Context, intent: Intent) {
    val id = intent.getStringExtra("id") ?: return
    PermissionNotice.clear(context, id)
    val words = RemoteInput.getResultsFromIntent(intent)?.getCharSequence("text")?.toString()?.take(4000)
    if (words != null && intent.getStringExtra("chat") == null) {
      Page.run("window.onQuestionAnswer&&window.onQuestionAnswer(${JSONObject.quote(id)},${JSONObject.quote(words)})")
      return
    }
    val allow = intent.getBooleanExtra("allow", false)
    val chat = intent.getStringExtra("chat") ?: return Page.run("window.onPermissionAnswer&&window.onPermissionAnswer(${JSONObject.quote(id)},$allow)")
    // of the bot, or of a chat of the computer: also with no page, and to the device where it waits
    val ctx = context.applicationContext
    val wait = goAsync()
    Thread {
      try { Bot.ask(ctx, JSONObject().put("do", "yes").put("id", id).put("yes", allow).put("chat", chat).put("device", intent.getStringExtra("device") ?: "").apply { if (words != null) put("text", words) }) } finally { wait.finish() }
    }.start()
  }
}

/** The app's page, for what happens outside it (a notification, a shared file, a chosen folder). */
object Page {
  @Volatile var web: java.lang.ref.WeakReference<android.webkit.WebView>? = null
  /** What a notification wants to see first */
  @Volatile var openAt = ""
  /** Is the app in front, and which page of it */
  @Volatile var front = false
  @Volatile var at = ""
  /** How much of it is under the bars of the system, in pixels */
  @Volatile var top = 0
  @Volatile var bottom = 0
  @Volatile var density = 1f
  fun bars(above: Int, under: Int, dots: Float) {
    if (top == above && bottom == under && density == dots) return
    top = above; bottom = under; density = dots
    run("window.__bars && window.__bars($above,$under,$dots)")
  }
  fun run(js: String) {
    val w = web?.get() ?: return
    w.post { w.evaluateJavascript(js, null) }
  }
}

/** The phone folder where the agent works. Rust uses normal paths, so Android's "all files" access is needed. */
object PhoneFolder {
  const val PICK = 4731
  const val ACCESS = 4732

  fun chosen(ctx: Context): File? =
    ctx.getSharedPreferences("daemon", Context.MODE_PRIVATE).getString("folder", null)?.let { File(it) }

  fun hasAccess(ctx: Context): Boolean =
    if (Build.VERSION.SDK_INT >= 30) Environment.isExternalStorageManager()
    else ContextCompat.checkSelfPermission(ctx, Manifest.permission.WRITE_EXTERNAL_STORAGE) == PackageManager.PERMISSION_GRANTED

  /** Opens the system page (or dialog) where the user gives the access. */
  @Suppress("DEPRECATION")
  fun askAccess(a: Activity) {
    if (Build.VERSION.SDK_INT >= 30) {
      try {
        a.startActivityForResult(Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, Uri.parse("package:${a.packageName}")), ACCESS)
      } catch (_: Exception) {
        a.startActivityForResult(Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION), ACCESS)
      }
    } else {
      ActivityCompat.requestPermissions(a, arrayOf(Manifest.permission.WRITE_EXTERNAL_STORAGE, Manifest.permission.READ_EXTERNAL_STORAGE), ACCESS)
    }
  }

  @Suppress("DEPRECATION")
  fun pick(a: Activity) {
    try {
      a.startActivityForResult(Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), PICK)
    } catch (e: Exception) {
      done("", "Il telefono non ha un selettore di cartelle.")
    }
  }

  fun picked(a: Activity, uri: Uri?) {
    if (uri == null) { done("", ""); return }
    val f = toFile(uri)
    if (f == null || !f.isDirectory || !f.canWrite()) {
      done("", "Questa cartella non si può usare: scegline una nella memoria del telefono o della scheda SD.")
      return
    }
    a.getSharedPreferences("daemon", Context.MODE_PRIVATE).edit().putString("folder", f.canonicalPath).apply()
    done(f.canonicalPath, "")
  }

  fun done(path: String, error: String) =
    Page.run("window.onFolderPicked&&window.onFolderPicked(${JSONObject.quote(path)},${JSONObject.quote(error)})")

  @Suppress("DEPRECATION")
  private fun toFile(uri: Uri): File? {
    val id = try { DocumentsContract.getTreeDocumentId(uri) } catch (_: Exception) { return null }
    val internal = Environment.getExternalStorageDirectory()
    return when (uri.authority) {
      "com.android.externalstorage.documents" -> {
        val (vol, rel) = id.split(":", limit = 2).let { it[0] to it.getOrElse(1) { "" } }
        when (vol) {
          "primary" -> File(internal, rel)
          "home" -> File(File(internal, "Documents"), rel)
          else -> File("/storage/$vol", rel)
        }
      }
      "com.android.providers.downloads.documents" ->
        if (id.startsWith("raw:")) File(id.removePrefix("raw:")) else if (id == "downloads") File(internal, "Download") else null
      else -> null
    }
  }
}

/** "Share with Daemon": files are copied inside the app, the page takes them as attachments. */
object ShareInbox {
  private val texts = mutableListOf<String>()
  private val files = mutableListOf<String>()
  private val SAFE_NAME = Regex("[/\\\\:\\x00-\\x1f]")
  private const val MAX = 60L * 1024 * 1024

  fun receive(a: Activity, i: Intent?) {
    if (i == null || (i.action != Intent.ACTION_SEND && i.action != Intent.ACTION_SEND_MULTIPLE)) return
    if (i.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) return // reopened from the recent apps
    val uris = mutableListOf<Uri>()
    @Suppress("DEPRECATION")
    if (i.action == Intent.ACTION_SEND) (i.getParcelableExtra<Uri>(Intent.EXTRA_STREAM))?.let { uris.add(it) }
    else i.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM)?.let { uris.addAll(it) }
    val text = listOfNotNull(i.getStringExtra(Intent.EXTRA_SUBJECT), i.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()).distinct().joinToString("\n").trim()
    val ctx = a.applicationContext
    Thread {
      val dir = File(ctx.cacheDir, "shared-in/${System.currentTimeMillis()}")
      val got = uris.take(20).mapNotNull { copy(ctx, it, dir) }
      synchronized(this) {
        if (text.isNotEmpty()) texts.add(text)
        files.addAll(got)
      }
      Page.run("window.onSharedToDaemon&&window.onSharedToDaemon(${uris.size - got.size})")
    }.start()
  }

  private fun copy(ctx: Context, u: Uri, dir: File): String? {
    var outFile: File? = null
    return try {
      // only what the other app really shares: a file:// link could point inside this very app
      if (u.scheme != "content" || u.authority == "${ctx.packageName}.fileprovider") null else {
        var name = "file"
        ctx.contentResolver.query(u, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c -> if (c.moveToFirst()) c.getString(0)?.let { name = it } }
        name = name.replace(SAFE_NAME, "_").trim('.', ' ').take(120).ifEmpty { "file" }
        if (!name.contains('.')) {
          android.webkit.MimeTypeMap.getSingleton().getExtensionFromMimeType(ctx.contentResolver.getType(u))?.let { name += ".$it" }
        }
        dir.mkdirs()
        var f = File(dir, name)
        var n = 1
        while (f.exists()) f = File(dir, "${n++}-$name")
        outFile = f
        var total = 0L
        ctx.contentResolver.openInputStream(u)?.use { input ->
          f.outputStream().use { out ->
            val buf = ByteArray(64 * 1024)
            while (true) {
              val r = input.read(buf)
              if (r < 0) break
              total += r
              if (total > MAX) throw IllegalStateException("too big")
              out.write(buf, 0, r)
            }
          }
        } ?: throw IllegalStateException("no stream")
        f.absolutePath
      }
    } catch (_: Exception) {
      try { outFile?.delete() } catch (_: Exception) {}
      null
    }
  }

  /** {"text": "...", "files": ["/path", ...]}, once. Copies older than two days are removed. */
  fun take(ctx: Context): String {
    val out = synchronized(this) {
      val j = JSONObject().put("text", texts.joinToString("\n\n")).put("files", JSONArray(files))
      texts.clear(); files.clear()
      j.toString()
    }
    Thread {
      val old = System.currentTimeMillis() - 2 * 24 * 3600 * 1000L
      File(ctx.cacheDir, "shared-in").listFiles()?.filter { (it.name.toLongOrNull() ?: 0L) < old }?.forEach { it.deleteRecursively() }
    }.start()
    return out
  }
}

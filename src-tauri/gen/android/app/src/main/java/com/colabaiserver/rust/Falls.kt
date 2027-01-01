package com.colabaiserver.rust

import android.app.Activity
import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.Context
import android.content.Intent
import android.os.Build
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebView
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * When something falls. What draws the pages is a process of its own: if it falls and nobody says what to do, Android closes the
 * whole app. Here the app opens again by itself. And every time it was closed by a fault, the log says why (the diagnosis in the
 * settings), since a phone shows nothing of it.
 */
object Falls {
  private fun at(ms: Long) = SimpleDateFormat("yyyy-MM-dd HH:mm:ss", Locale.US).format(Date(ms))
  private fun log(ctx: Context, words: String) {
    try {
      val f = File(ctx.dataDir, "logs/app.log")
      f.parentFile?.mkdirs()
      f.appendText("[${at(System.currentTimeMillis())}] [WARN] [app] $words\n")
    } catch (_: Exception) {}
  }

  /** The page of the app has lost what draws it (called by the client wry generates: app/build.gradle.kts). True = dealt with. */
  @JvmStatic
  fun page(view: WebView, detail: RenderProcessGoneDetail): Boolean {
    val ctx = view.context.applicationContext
    val notes = ctx.getSharedPreferences("falls", Context.MODE_PRIVATE)
    val now = System.currentTimeMillis()
    val often = now - notes.getLong("page", 0L) < 30_000L // it falls again at once: opening it for ever would be worse
    notes.edit().putLong("page", now).commit()
    log(ctx, "La pagina dell'app è caduta (${if (detail.didCrash()) "errore del motore" else "poca memoria"}): ${if (often) "chiudo" else "riapro"}.")
    val front = (Page.web?.get()?.context as? Activity ?: view.context as? Activity)?.hasWindowFocus() == true
    if (!often && front) ctx.packageManager.getLaunchIntentForPackage(ctx.packageName)?.component?.let { ctx.startActivity(Intent.makeRestartActivityTask(it)) }
    Runtime.getRuntime().exit(0)
    return true
  }

  /** At the beginning: a fault of the code leaves its lines, and the ones the system has noted since the last time are written. */
  fun begin(ctx: Context) {
    val old = Thread.getDefaultUncaughtExceptionHandler()
    Thread.setDefaultUncaughtExceptionHandler { t, e ->
      log(ctx, "Errore dell'app: " + e.stackTraceToString().lines().take(14).joinToString(" | ") { it.trim() }.take(1800))
      old?.uncaughtException(t, e)
    }
    if (Build.VERSION.SDK_INT < 30) return
    Thread {
      try {
        val notes = ctx.getSharedPreferences("falls", Context.MODE_PRIVATE)
        val seen = notes.getLong("seen", System.currentTimeMillis() - 2 * 86_400_000L)
        val all = (ctx.getSystemService(Context.ACTIVITY_SERVICE) as ActivityManager).getHistoricalProcessExitReasons(null, 0, 16)
        for (x in all.filter { it.timestamp > seen }.sortedBy { it.timestamp }) {
          val why = when (x.reason) {
            ApplicationExitInfo.REASON_CRASH -> "errore dell'app"
            ApplicationExitInfo.REASON_CRASH_NATIVE -> "errore grave"
            ApplicationExitInfo.REASON_ANR -> "non rispondeva"
            ApplicationExitInfo.REASON_LOW_MEMORY -> "poca memoria"
            ApplicationExitInfo.REASON_EXCESSIVE_RESOURCE_USAGE -> "troppe risorse"
            ApplicationExitInfo.REASON_INITIALIZATION_FAILURE -> "non è partita"
            ApplicationExitInfo.REASON_SIGNALED -> "chiusa dal sistema (segnale ${x.status})"
            else -> continue
          }
          log(ctx, "Chiusura del ${at(x.timestamp)}: $why · ${x.processName.substringAfter(ctx.packageName).ifEmpty { "app" }} · memoria ${x.pss / 1024} MB · ${(x.description ?: "").take(400)}")
        }
        all.maxOfOrNull { it.timestamp }?.let { notes.edit().putLong("seen", maxOf(it, seen)).apply() }
      } catch (_: Exception) {}
    }.start()
  }
}

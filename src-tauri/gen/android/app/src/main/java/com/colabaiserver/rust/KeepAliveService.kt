package com.colabaiserver.rust

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.NotificationCompat

/**
 * Foreground service started while the app is generating (chat answer, image/video, model start).
 * It keeps the process in the foreground state with a CPU wake lock and a Wi-Fi lock, so turning
 * the screen off does not freeze the app or drop its network connection mid-generation.
 * It stops itself when the work ends (or after 2 hours as a battery safety net).
 */
class KeepAliveService : Service() {
  private var wakeLock: PowerManager.WakeLock? = null
  private var wifiLock: WifiManager.WifiLock? = null

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    if (intent?.action == ACTION_STOP) {
      stopEverything()
      return START_NOT_STICKY
    }
    val label = intent?.getStringExtra(EXTRA_LABEL) ?: "Lavoro in corso"
    val notification = buildNotification(label)
    try {
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        startForeground(NOTIF_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
      } else {
        startForeground(NOTIF_ID, notification)
      }
    } catch (_: RuntimeException) {
      stopEverything()
      return START_NOT_STICKY
    }
    acquireLocks()
    return START_NOT_STICKY
  }

  // Android 15+: dataSync services have a daily time budget; stop cleanly when it is exhausted
  override fun onTimeout(startId: Int, fgsType: Int) {
    stopEverything()
  }

  override fun onDestroy() {
    releaseLocks()
    super.onDestroy()
  }

  private fun acquireLocks() {
    val wl = wakeLock ?: (getSystemService(Context.POWER_SERVICE) as PowerManager)
      .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "ColabAI:generation")
      .apply { setReferenceCounted(false) }
      .also { wakeLock = it }
    wl.acquire(2 * 60 * 60 * 1000L)
    if (wifiLock?.isHeld != true) {
      val wm = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
      val mode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        WifiManager.WIFI_MODE_FULL_LOW_LATENCY
      } else {
        @Suppress("DEPRECATION")
        WifiManager.WIFI_MODE_FULL_HIGH_PERF
      }
      wifiLock = wm.createWifiLock(mode, "ColabAI:generation").apply {
        setReferenceCounted(false)
        acquire()
      }
    }
  }

  private fun releaseLocks() {
    try { if (wakeLock?.isHeld == true) wakeLock?.release() } catch (_: Exception) {}
    try { if (wifiLock?.isHeld == true) wifiLock?.release() } catch (_: Exception) {}
    wakeLock = null
    wifiLock = null
  }

  private fun stopEverything() {
    releaseLocks()
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
      stopForeground(STOP_FOREGROUND_REMOVE)
    } else {
      @Suppress("DEPRECATION")
      stopForeground(true)
    }
    stopSelf()
  }

  private fun buildNotification(label: String): Notification {
    val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
      nm.createNotificationChannel(
        NotificationChannel(CHANNEL_ID, "Generazione in corso", NotificationManager.IMPORTANCE_LOW).apply {
          description = "Mantiene la connessione attiva mentre l'app genera a schermo spento"
          setShowBadge(false)
        }
      )
    }
    val open = PendingIntent.getActivity(
      this, 0,
      Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
      PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
    )
    return NotificationCompat.Builder(this, CHANNEL_ID)
      .setContentTitle("Prometio")
      .setContentText(label)
      .setSmallIcon(R.drawable.ic_stat_daemon)
      .setOngoing(true)
      .setOnlyAlertOnce(true)
      .setContentIntent(open)
      .setPriority(NotificationCompat.PRIORITY_LOW)
      .build()
  }

  companion object {
    private const val CHANNEL_ID = "colab_ai_keepalive"
    private const val NOTIF_ID = 4711
    const val ACTION_STOP = "com.colabaiserver.rust.KEEPALIVE_STOP"
    const val EXTRA_LABEL = "label"
  }
}

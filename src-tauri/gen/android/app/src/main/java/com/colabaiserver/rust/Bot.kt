package com.colabaiserver.rust

import android.app.AlarmManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.Uri
import android.os.BatteryManager
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import androidx.core.app.NotificationCompat
import androidx.core.app.RemoteInput
import androidx.core.content.ContextCompat
import org.json.JSONObject
import java.io.File
import java.util.concurrent.Executors

/**
 * The bot with the app closed (src/bot.rs). An alarm of the system wakes the phone when something is due, the work is done in
 * a service with its notification, and then everything sleeps again: nothing stays on in between, so it costs no battery.
 */
object Bot {
  init { System.loadLibrary("colab_ai_server_lib") }

  /** {"do": "due" | "remind" | "reply" | "look" | "next" | "snooze" | "yes", …} → {"said": […], "next": milliseconds or 0, "on",
   *  "away"}. It can take minutes: never on the thread of the screen. */
  @JvmStatic external fun run(dir: String, order: String): String

  /** The app is open: from now on the engine can call this class. */
  @JvmStatic external fun hello()

  /** What the page without a window has answered. */
  @JvmStatic external fun done(req: Long, ok: Boolean, data: String)

  // ---------------------------------------------------------------- from the engine, while it works
  /** "says": the bot has something to tell · "asks": it waits for a yes · "asked": it does not wait any more · "read": the user has
   *  seen its chat. With the bot on the screen nothing is needed: it is all there. */
  @JvmStatic
  fun show(what: String, json: String) {
    val ctx = app ?: return
    val o = try { JSONObject(json) } catch (_: Exception) { return }
    when (what) {
      "says" -> if (o.optBoolean("remind") || !Page.front || Page.at != "bot") BotNotice.show(ctx, o)
      // of a chat of the computer ("open"): with the app in front the page itself says it
      "asks" -> if (!Page.front || (!o.has("open") && Page.at != "bot")) PermissionNotice.show(ctx, o.optString("id"), o.optString("label").take(300),
        o.optJSONArray("choices")?.let { l -> (0 until minOf(l.length(), 4)).map { i -> l.optString(i).take(80) } }, o)
      "asked" -> PermissionNotice.clear(ctx, o.optString("id"))
      "read" -> BotNotice.clearAll(ctx)
    }
  }

  fun open(ctx: Context) {
    app = ctx
    try { hello() } catch (_: Throwable) {}
  }

  // ---------------------------------------------------------------- the browser with the app closed
  private val ui = Handler(Looper.getMainLooper())
  @Volatile private var web: AgentBrowserBridge? = null
  @Volatile private var app: Context? = null
  private val activeAsks = java.util.concurrent.atomic.AtomicInteger(0)

  /** Called by the engine: something for the page the bot is working on. */
  @JvmStatic
  fun browser(req: Long, op: String, arg: String) {
    ui.post {
      try {
        val ctx = app ?: throw IllegalStateException("manca l'app")
        val b = web ?: AgentBrowserBridge(ctx, null, null).also {
          it.answer = { r, ok, data -> done(r, ok, data) }
          it.setAdblock(File(ctx.dataDir, "adblock_hosts.txt").path, true)
          web = it
        }
        when (op) {
          "open" -> b.open(req, arg)
          "eval" -> b.eval(req, arg)
          "shot" -> b.shot(req, arg)
          "click" -> b.click(req, arg)
          "drag" -> b.drag(req, arg)
          "scroll" -> b.scroll(req, arg)
          "key" -> b.key(req, arg)
          "downloads" -> b.downloads(req, arg)
          "view" -> done(req, true, "ok") // it has one size only
          else -> done(req, false, "operazione non disponibile")
        }
      } catch (e: Throwable) { // a phone without a WebView, or that is updating it
        done(req, false, e.message ?: "il browser non si è aperto")
      }
    }
  }

  private fun closeBrowser() = ui.post { web?.end(); web = null }

  // ---------------------------------------------------------------- orders
  fun dir(ctx: Context): String = ctx.dataDir.canonicalPath

  /** `rest`: the next alarm does not ring before so many milliseconds. */
  fun ask(ctx: Context, order: JSONObject, rest: Long = 0): JSONObject {
    app = ctx
    activeAsks.incrementAndGet()
    val r = try {
      val b = ctx.getSystemService(Context.BATTERY_SERVICE) as BatteryManager
      order.put("battery", b.getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY)).put("charging", b.isCharging)
        .put("page", Page.web?.get() != null) // the app is there, with its page
      try { JSONObject(run(dir(ctx), order.toString())) } catch (_: Exception) { JSONObject() }
    } finally {
      if (activeAsks.decrementAndGet() == 0 && web != null) closeBrowser()
    }
    if (r.has("next")) { r.optLong("next").let { schedule(ctx, if (it > 0) maxOf(it, System.currentTimeMillis() + rest) else it, r.optBoolean("look")) }; BotLook.keep(ctx, r.optBoolean("on") || r.optBoolean("follow"), r.optBoolean("away") || r.optBoolean("follow")) }
    return r
  }

  /** Is there something new where the bot lives? What it has said and what it asks are shown. */
  fun look(ctx: Context, quick: Boolean = false) {
    val req = JSONObject().put("do", "look").put("quick", quick)
    val said = ask(ctx, req).optJSONArray("said")
    for (i in 0 until (said?.length() ?: 0)) show("says", said!!.getJSONObject(i).toString())
  }

  /** When the next alarm rings (0 = none), as far as this process knows. */
  @Volatile private var ringsAt = 0L

  /** The app goes behind while a chat of the computer is at work: a look soon, unless something rings before. */
  fun followSoon(ctx: Context) {
    val at = System.currentTimeMillis() + 60_000L
    if (ringsAt <= 0L || ringsAt > at) schedule(ctx, at, look = true)
  }

  /** The alarm for the next thing to do; none = no alarm. `look`: only to see if the bot, that lives elsewhere, has something to say. */
  fun schedule(ctx: Context, next: Long, look: Boolean = false) {
    ringsAt = next
    val am = ctx.getSystemService(Context.ALARM_SERVICE) as AlarmManager
    val ring = PendingIntent.getBroadcast(ctx, 0, Intent(ctx, BotAlarm::class.java).setAction(BotAlarm.RING).putExtra("look", look), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
    if (next <= 0L) { am.cancel(ring); return }
    val at = maxOf(next, System.currentTimeMillis() + 1000)
    try {
      // to the minute, also with the phone asleep; without the right to it the system rings within some minutes
      if (Build.VERSION.SDK_INT < 31 || am.canScheduleExactAlarms()) am.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, ring)
      else am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, ring)
    } catch (_: SecurityException) {
      am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, ring)
    }
  }

  /**
   * The system does not let the work begin (the battery of the app on "restricted", the hours of the day used up). The
   * reminders are shown all the same: they need nothing. The rest is tried again in half an hour, or at the next opening:
   * never at once, or the phone would ring every second.
   */
  fun without(ctx: Context, order: JSONObject) {
    if (order.optString("do") == "reply") {
      BotNotice.show(ctx, JSONObject().put("title", "Prometio").put("line", "Android non mi lascia lavorare adesso.").put("text", "Android non mi lascia lavorare adesso. Apri Prometio e scrivimelo lì: «${order.optString("text").take(300)}»"), order.optString("tag"))
      return
    }
    val said = ask(ctx, JSONObject().put("do", "remind"), 30 * 60 * 1000L).optJSONArray("said")
    for (i in 0 until (said?.length() ?: 0)) BotNotice.show(ctx, said!!.getJSONObject(i))
  }

  fun start(ctx: Context, order: JSONObject) {
    ContextCompat.startForegroundService(ctx, Intent(ctx, BotService::class.java).putExtra("order", order.toString()))
  }
}

/** The alarm, the phone switched on again, the clock changed, the app updated. */
class BotAlarm : BroadcastReceiver() {
  override fun onReceive(context: Context, intent: Intent) {
    val ctx = context.applicationContext
    val due = JSONObject().put("do", "due")
    // a look takes a few seconds over mobile network: prefer an expedited JobService (no 10s BroadcastReceiver cap,
    // full Doze network access, no visible "working" notification), falling back to goAsync() only if JobScheduler rejects
    if (intent.action == RING && intent.getBooleanExtra("look", false)) {
      if (BotLook.now(ctx)) return
      val wait = goAsync()
      val pm = ctx.getSystemService(Context.POWER_SERVICE) as PowerManager
      val wl = try { pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Daemon:bot-look").apply { setReferenceCounted(false); acquire(15_000L) } } catch (_: Exception) { null }
      Thread {
        try { Bot.look(ctx, quick = true) } finally {
          try { if (wl?.isHeld == true) wl.release() } catch (_: Exception) {}
          wait.finish()
        }
      }.start()
      return
    }
    // an exact alarm gives the right to start a service from behind, but not always
    if (intent.action == RING) try { Bot.start(ctx, due); return } catch (_: Exception) {}
    val wait = goAsync()
    Thread {
      try { if (intent.action == RING) Bot.without(ctx, due) else Bot.ask(ctx, JSONObject().put("do", "next")) } finally { wait.finish() }
    }.start()
  }

  companion object { const val RING = "com.colabaiserver.rust.BOT_RING" }
}

/** Now and then, with the app closed: is there something new on the other devices? A task written there, or, if the bot lives
 *  on one of them, something it has said or asks. One small request, together with what the other apps do in the background. */
class BotLook : JobService() {
  override fun onStartJob(p: JobParameters): Boolean {
    val ctx = applicationContext
    Thread {
      try { Bot.look(ctx, quick = false) } finally {
        jobFinished(p, false)
      }
    }.start()
    return true
  }
  override fun onStopJob(p: JobParameters) = false

  companion object {
    private const val ID = 4742
    private const val ID_NOW = 4743

    /** Immediate one-shot sync triggered by BotAlarm: gets full network access in Doze without 10s BroadcastReceiver limits. */
    fun now(ctx: Context): Boolean {
      return try {
        val js = ctx.getSystemService(Context.JOB_SCHEDULER_SERVICE) as JobScheduler
        val b = JobInfo.Builder(ID_NOW, ComponentName(ctx, BotLook::class.java))
          .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
        if (Build.VERSION.SDK_INT >= 31) b.setExpedited(true) else b.setOverrideDeadline(0L)
        js.schedule(b.build()) == JobScheduler.RESULT_SUCCESS
      } catch (_: Throwable) {
        false
      }
    }

    /** `away`: the bot lives on another device, and speaks from there: a look every quarter of an hour, else every hour. */
    fun keep(ctx: Context, on: Boolean, away: Boolean) {
      val js = ctx.getSystemService(Context.JOB_SCHEDULER_SERVICE) as JobScheduler
      if (!on) { js.cancel(ID); js.cancel(ID_NOW); return }
      val every = (if (away) 15 else 60) * 60 * 1000L
      if (js.allPendingJobs.any { it.id == ID && it.intervalMillis == every }) return
      try {
        js.schedule(
          JobInfo.Builder(ID, ComponentName(ctx, BotLook::class.java))
            .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY).setPeriodic(every).setPersisted(true).build()
        )
      } catch (_: RuntimeException) {} // the alarms work all the same
    }
  }
}

/** What the user presses or writes on a notification of the bot. */
class BotReceiver : BroadcastReceiver() {
  override fun onReceive(context: Context, intent: Intent) {
    val ctx = context.applicationContext
    val tag = intent.getStringExtra("tag") ?: return
    val text = RemoteInput.getResultsFromIntent(intent)?.getCharSequence("text")?.toString()?.trim()
    when {
      !text.isNullOrEmpty() -> {
        BotNotice.thinking(ctx, tag, text)
        val reply = JSONObject().put("do", "reply").put("text", text.take(4000)).put("tag", tag)
        try { Bot.start(ctx, reply) } catch (_: Exception) { Bot.without(ctx, reply) }
      }
      intent.action == LATER -> {
        BotNotice.clear(ctx, tag)
        val wait = goAsync()
        Thread {
          try { Bot.ask(ctx, JSONObject().put("do", "snooze").put("task", intent.getStringExtra("task") ?: "")) } finally { wait.finish() }
        }.start()
      }
      else -> BotNotice.clear(ctx, tag)
    }
  }

  companion object {
    const val LATER = "com.colabaiserver.rust.BOT_LATER"
    const val DONE = "com.colabaiserver.rust.BOT_DONE"
  }
}

object BotNotice {
  const val ID = 4740
  private const val SAYS = "daemon_bot_v2"
  private const val SAYS_OLD = "daemon_bot"
  private const val NIGHT = "daemon_bot_night"
  private const val REMIND = "daemon_remind"
  const val WORK = "daemon_bot_work"
  @Volatile private var channelsReady = false

  fun channels(ctx: Context) {
    if (Build.VERSION.SDK_INT < 26 || channelsReady) return
    val nm = ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
    try { nm.deleteNotificationChannel(SAYS_OLD) } catch (_: Exception) {}
    nm.createNotificationChannels(
      listOf(
        NotificationChannel(REMIND, "Promemoria", NotificationManager.IMPORTANCE_HIGH),
        NotificationChannel(SAYS, "Bot", NotificationManager.IMPORTANCE_HIGH).apply { description = "Risposte e aggiornamenti del bot" },
        NotificationChannel(NIGHT, "Bot, di notte", NotificationManager.IMPORTANCE_LOW).apply { description = "Senza suono, nelle ore di silenzio" },
        NotificationChannel(WORK, "Bot al lavoro", NotificationManager.IMPORTANCE_MIN).apply { setShowBadge(false) },
      )
    )
    channelsReady = true
  }

  private fun press(ctx: Context, action: String, tag: String, task: String, code: Int, can: Int) = PendingIntent.getBroadcast(
    ctx, code,
    // the address tells the notifications apart: extras alone do not
    Intent(ctx, BotReceiver::class.java).setAction(action).setData(Uri.fromParts("daemon-bot", tag, null)).putExtra("tag", tag).putExtra("task", task),
    PendingIntent.FLAG_UPDATE_CURRENT or can,
  )

  private fun base(ctx: Context, channel: String): NotificationCompat.Builder {
    channels(ctx)
    val open = PendingIntent.getActivity(
      ctx, 6, Intent(ctx, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP).putExtra("open", "bot"),
      PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
    )
    return NotificationCompat.Builder(ctx, channel).setSmallIcon(R.drawable.ic_stat_daemon).setContentIntent(open).setAutoCancel(true)
  }

  private const val GROUP = "daemon-bot"

  /** More than one: together, under one that opens the bot. (Android makes a group by itself, but its one opens the app
   *  anywhere.) With a single notification nothing of it is seen. */
  private fun gather(ctx: Context) {
    val head = base(ctx, NIGHT).setGroup(GROUP).setGroupSummary(true).setGroupAlertBehavior(NotificationCompat.GROUP_ALERT_CHILDREN).setContentTitle("Prometio").build()
    (ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager).notify(GROUP, ID, head)
  }

  /** One goes away, and the one above them all with the last. */
  fun clear(ctx: Context, tag: String) {
    val nm = ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
    nm.cancel(tag, ID)
    if (nm.activeNotifications.none { it.id == ID && it.tag != GROUP && it.tag != tag }) nm.cancel(GROUP, ID)
  }

  /** The user is reading its chat: what it had said there is no longer news. The reminders stay, until "Fatto". */
  fun clearAll(ctx: Context) {
    val nm = ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
    val l = nm.activeNotifications.filter { it.id == ID && it.tag != GROUP }
    l.filter { Build.VERSION.SDK_INT < 26 || it.notification.channelId != REMIND }.forEach { nm.cancel(it.tag, ID) }
    if (l.none { Build.VERSION.SDK_INT >= 26 && it.notification.channelId == REMIND }) nm.cancel(GROUP, ID)
  }

  fun working(ctx: Context, title: String): Notification =
    base(ctx, WORK).setContentTitle(title.ifEmpty { "Il bot sta lavorando" }).setOngoing(true).setProgress(0, 0, true).setPriority(NotificationCompat.PRIORITY_MIN).build()

  /** The answer is being written: the notification stays, with what the user has just said. */
  fun thinking(ctx: Context, tag: String, text: String) {
    val nm = ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
    nm.notify(tag, ID, base(ctx, NIGHT).setGroup(GROUP).setContentTitle("Prometio ci pensa…").setContentText(text).setOnlyAlertOnce(true).setProgress(0, 0, true).build())
  }

  /** `tag`: the notification it takes the place of (an answer to an answer). */
  fun show(ctx: Context, said: JSONObject, tag: String = "") {
    val remind = said.optBoolean("remind")
    val id = tag.ifEmpty { said.optString("task").ifEmpty { said.optString("id") } }.ifEmpty { System.currentTimeMillis().toString() }
    val (line, text) = said.optString("line") to said.optString("text")
    val b = base(ctx, if (remind) REMIND else if (said.optBoolean("hushed")) NIGHT else SAYS)
      .setContentTitle(said.optString("title").ifEmpty { "Prometio" })
      .setContentText(line)
      .setStyle(NotificationCompat.BigTextStyle().bigText(text))
      .setCategory(if (remind) NotificationCompat.CATEGORY_REMINDER else NotificationCompat.CATEGORY_MESSAGE)
      .setPriority(if (said.optBoolean("hushed") && !remind) NotificationCompat.PRIORITY_LOW else NotificationCompat.PRIORITY_HIGH)
      .setWhen(said.optLong("at", System.currentTimeMillis())).setShowWhen(true)
      .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
      .setPublicVersion(NotificationCompat.Builder(ctx, SAYS).setSmallIcon(R.drawable.ic_stat_daemon).setContentTitle(if (remind) "Promemoria" else "Prometio ha qualcosa per te").build())
    if (remind) {
      b.addAction(0, "Fatto", press(ctx, BotReceiver.DONE, id, "", 11, PendingIntent.FLAG_IMMUTABLE))
      b.addAction(0, "Tra 10 minuti", press(ctx, BotReceiver.LATER, id, said.optString("task"), 12, PendingIntent.FLAG_IMMUTABLE))
    } else {
      // the text written there is put in the intent by the system: it must be one that can change
      val reply = press(ctx, "reply", id, "", 13, if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0)
      b.addAction(NotificationCompat.Action.Builder(0, "Rispondi", reply).addRemoteInput(RemoteInput.Builder("text").setLabel("Rispondi al bot").build()).setAllowGeneratedReplies(true).setAuthenticationRequired(true).build())
    }
    try {
      (ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager).notify(id, ID, b.setGroup(GROUP).build())
      gather(ctx)
    } catch (_: SecurityException) {}
  }
}

/** The work: one order at a time, then it goes away. */
class BotService : Service() {
  private val line = Executors.newSingleThreadExecutor()
  private val ui = Handler(Looper.getMainLooper())
  private var orders = 0
  private var lastStartId = 0
  private var lock: PowerManager.WakeLock? = null

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    val order = try { JSONObject(intent?.getStringExtra("order") ?: "{}") } catch (_: Exception) { JSONObject() }
    val n = BotNotice.working(this, "")
    try {
      if (Build.VERSION.SDK_INT >= 29) startForeground(WORK_ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC) else startForeground(WORK_ID, n)
    } catch (_: RuntimeException) { // Android 15+: it had its hours for today
      Thread { Bot.without(applicationContext, order) }.start()
      stopSelf(startId)
      return START_NOT_STICKY
    }
    val wl = lock ?: (getSystemService(Context.POWER_SERVICE) as PowerManager)
      .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Daemon:bot")
      .apply { setReferenceCounted(false) }
      .also { lock = it }
    wl.acquire(30 * 60 * 1000L)
    orders++
    lastStartId = startId
    val ctx = applicationContext
    line.execute {
      try {
        val r = Bot.ask(ctx, order)
        val said = r.optJSONArray("said")
        val tag = order.optString("tag")
        for (i in 0 until (said?.length() ?: 0)) {
          val s = said!!.getJSONObject(i)
          if (i == 0 && tag.isNotEmpty()) BotNotice.show(ctx, s, tag) else Bot.show("says", s.toString()) // nothing over the bot itself
        }
        // nothing came back: the answer it was waiting for must not turn for ever
        if (order.has("tag") && (said?.length() ?: 0) == 0) BotNotice.clear(ctx, order.optString("tag"))
        Page.run("window.onBotWorked&&window.onBotWorked()")
      } catch (_: Exception) {
      } finally {
        ui.post { if (--orders <= 0) stopSelf(lastStartId) }
      }
    }
    return START_NOT_STICKY
  }

  // Android 15+: these services have a time for each day; what is left is done at the next alarm
  override fun onTimeout(startId: Int, fgsType: Int) = stopSelf()

  override fun onDestroy() {
    try { if (lock?.isHeld == true) lock?.release() } catch (_: Exception) {}
    line.shutdown()
    super.onDestroy()
  }

  companion object { private const val WORK_ID = 4741 }
}

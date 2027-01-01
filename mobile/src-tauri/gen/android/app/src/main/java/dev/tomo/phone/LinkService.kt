package dev.tomo.phone

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import org.json.JSONObject
import java.io.File
import java.util.Locale
import kotlin.concurrent.thread

private const val STATE = 1
private const val STATE_CHANNEL = "state"
private const val NEEDS_CHANNEL = "needs"
private const val NEWS_CHANNEL = "news"

/** Keeps the link while the app is not on the screen, and rings when a Bot needs the user. */
class LinkService : Service() {
  private val manager by lazy { getSystemService(NotificationManager::class.java) }
  private var running = false

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    for ((id, name, importance) in listOf(
      Triple(STATE_CHANNEL, R.string.channel_state, NotificationManager.IMPORTANCE_LOW),
      Triple(NEEDS_CHANNEL, R.string.channel_needs, NotificationManager.IMPORTANCE_HIGH),
      Triple(NEWS_CHANNEL, R.string.channel_news, NotificationManager.IMPORTANCE_HIGH),
    )) manager.createNotificationChannel(NotificationChannel(id, getString(name), importance))
    val type = if (Build.VERSION.SDK_INT >= 34) ServiceInfo.FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING else 0
    if (!running) ServiceCompat.startForeground(this, STATE, state(getString(R.string.connecting)), type)
    if (!paired(this)) {
      stopForeground(STOP_FOREGROUND_REMOVE)
      stopSelf()
      return START_NOT_STICKY
    }
    intent?.takeIf { it.hasExtra("seen") }?.let {
      val seen = it.getBooleanExtra("seen", false)
      Link.seen(seen)
      // In the app the user sees all of it.
      if (seen) manager.activeNotifications.filter { n -> n.id != STATE }.forEach { n -> manager.cancel(n.tag, n.id) }
    }
    if (!running) {
      running = true
      thread(name = "rings") { ring() }
    }
    return START_STICKY
  }

  private fun ring() {
    Link.start(filesDir.parent ?: filesDir.path, Locale.getDefault().language == "zh")
    while (true) {
      val line = Link.next()
      if (line.isEmpty()) return
      val news = JSONObject(line)
      when (news.getString("kind")) {
        "state" -> {
          val (online, all) = news.getInt("online") to news.getInt("all")
          manager.notify(STATE, state(when {
            online == 0 -> getString(R.string.away)
            all == 1 -> getString(R.string.connected)
            else -> getString(R.string.connected_some, online, all)
          }))
        }
        "show" -> {
          val open = Intent(this, MainActivity::class.java).putExtra("open", news.getString("open"))
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
          val key = news.getString("key")
          val intent = PendingIntent.getActivity(this, key.hashCode(), open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
          val text = news.getString("text")
          manager.notify(key, 2, NotificationCompat.Builder(this, if (news.getBoolean("needs")) NEEDS_CHANNEL else NEWS_CHANNEL)
            .setSmallIcon(R.drawable.ic_ring).setContentTitle(news.getString("title")).setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text)).setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            // The system would put them together and let only one of them ring.
            .setGroup(key).setAutoCancel(true).setContentIntent(intent).build())
        }
        "clear" -> manager.cancel(news.getString("key"), 2)
      }
    }
  }

  private fun state(text: String) = NotificationCompat.Builder(this, STATE_CHANNEL)
    .setSmallIcon(R.drawable.ic_ring).setContentTitle(text).setOngoing(true).setShowWhen(false)
    .setContentIntent(PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE))
    .build()

  companion object {
    private fun paired(context: Context): Boolean {
      val book = File(context.filesDir.parentFile, "link.json")
      return runCatching { JSONObject(book.readText()).getJSONObject("computers").length() > 0 }.getOrDefault(false)
    }

    /** Starts it when there is a computer to follow. `seen` tells whether the page is on the screen. */
    fun start(context: Context, seen: Boolean?) {
      if (!paired(context)) return
      val intent = Intent(context, LinkService::class.java)
      seen?.let { intent.putExtra("seen", it) }
      runCatching { ContextCompat.startForegroundService(context, intent) }
    }
  }
}

/** The phone was started, or the app was replaced by a newer one. */
class StartReceiver : BroadcastReceiver() {
  override fun onReceive(context: Context, intent: Intent) = LinkService.start(context, null)
}

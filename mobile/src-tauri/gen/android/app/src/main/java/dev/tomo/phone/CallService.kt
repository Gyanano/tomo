package dev.tomo.phone

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat

/** Lives with the page, never with the auto-started message service. */
class CallService : Service() {
  private val audio by lazy { getSystemService(AudioManager::class.java) }
  private val wake by lazy {
    getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Tomo:call")
  }
  private var speaker = false
  private val devices = object : AudioDeviceCallback() {
    override fun onAudioDevicesAdded(added: Array<AudioDeviceInfo>) { select(speaker) }
    override fun onAudioDevicesRemoved(removed: Array<AudioDeviceInfo>) { select(speaker) }
  }

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    val title = getString(R.string.calling)
    val manager = getSystemService(NotificationManager::class.java)
    manager.createNotificationChannel(NotificationChannel("call", title, NotificationManager.IMPORTANCE_LOW))
    val notification = NotificationCompat.Builder(this, "call")
      .setSmallIcon(R.drawable.ic_ring).setContentTitle(title).setOngoing(true)
      .setContentIntent(PendingIntent.getActivity(this, 3, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE))
      .build()
    runCatching {
      val type = if (Build.VERSION.SDK_INT >= 30) ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE else 0
      ServiceCompat.startForeground(this, 3, notification, type)
      if (!active) return stop()
      if (current == null) {
        current = this
        wake.acquire(3_600_000L) // The kernel ends every call within an hour.
        audio.registerAudioDeviceCallback(devices, null)
      }
      select(false)
    }.onFailure { return stop() }
    ready(true)
    return START_NOT_STICKY
  }

  private fun stop(): Int {
    session = null
    ready(false)
    stopSelf()
    return START_NOT_STICKY
  }

  // A headset can disappear between enumeration and selection. Never override a cellular call.
  @Suppress("DEPRECATION")
  private fun select(loud: Boolean): Boolean = runCatching {
    if (current !== this || !active) return false
    if (audio.mode == AudioManager.MODE_IN_CALL || audio.mode == AudioManager.MODE_RINGTONE) return false
    audio.mode = AudioManager.MODE_IN_COMMUNICATION
    if (Build.VERSION.SDK_INT >= 31) {
      val outputs = audio.availableCommunicationDevices
      val external = outputs.firstOrNull { it.type in setOf(AudioDeviceInfo.TYPE_BLUETOOTH_SCO,
        AudioDeviceInfo.TYPE_BLE_HEADSET, AudioDeviceInfo.TYPE_WIRED_HEADSET,
        AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_USB_HEADSET) }
      val device = if (loud) outputs.find { it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER }
        else external ?: outputs.find { it.type == AudioDeviceInfo.TYPE_BUILTIN_EARPIECE }
      if (device == null) audio.clearCommunicationDevice()
      else if (!audio.setCommunicationDevice(device)) return false
    } else {
      audio.isSpeakerphoneOn = loud
    }
    speaker = loud
    true
  }.getOrDefault(false)

  @Suppress("DEPRECATION")
  override fun onDestroy() {
    if (current === this) {
      current = null
      runCatching { audio.unregisterAudioDeviceCallback(devices) }
      runCatching {
        if (Build.VERSION.SDK_INT >= 31) audio.clearCommunicationDevice() else audio.isSpeakerphoneOn = false
        if (audio.mode == AudioManager.MODE_IN_COMMUNICATION) audio.mode = AudioManager.MODE_NORMAL
      }
      if (wake.isHeld) wake.release()
    }
    super.onDestroy()
  }

  companion object {
    private var current: CallService? = null
    private var session: String? = null
    private var pending: ((Boolean) -> Unit)? = null
    private fun ready(ok: Boolean) {
      val reply = pending
      pending = null
      reply?.invoke(ok)
    }
    val active get() = session != null

    // WebView asks for RECORD_AUDIO on the first getUserMedia. Only start after it succeeds.
    fun begin(context: Context, id: String, reply: (Boolean) -> Unit) {
      if (context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) return reply(false)
      ready(false)
      session = id
      pending = reply
      runCatching { ContextCompat.startForegroundService(context, Intent(context, CallService::class.java)) }
        .onFailure { session = null; ready(false) }
    }

    fun resumeRoute() {
      current?.let { it.select(it.speaker) }
    }

    fun end(context: Context, id: String? = session): Boolean {
      if (id == null || id != session) return false
      session = null
      ready(false)
      return runCatching { context.stopService(Intent(context, CallService::class.java)) }.getOrDefault(false)
    }

    fun route(id: String, loud: Boolean) = id == session && current?.select(loud) == true
  }
}

package dev.tomo.phone

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.app.KeyguardManager
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import androidx.core.app.ActivityCompat
import androidx.core.app.NotificationManagerCompat
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

@InvokeArg
class Wish { lateinit var wish: String }

/** What the page asks of the phone itself. */
@TauriPlugin
class SystemPlugin(private val activity: Activity) : Plugin(activity) {
  @Command
  fun ask(invoke: Invoke) {
    val answer = JSObject()
    val wish = invoke.parseArgs(Wish::class.java).wish
    if (wish.startsWith("call:")) {
      activity.runOnUiThread {
        val session = wish.substringAfterLast(':')
        fun reply(ok: Boolean) {
          answer.put("ok", ok)
          invoke.resolve(answer)
        }
        when (wish.substringBeforeLast(':')) {
          "call:start" -> CallService.begin(activity, session, ::reply)
          "call:stop" -> reply(CallService.end(activity, session))
          "call:speaker" -> reply(CallService.route(session, true))
          "call:private" -> reply(CallService.route(session, false))
          else -> reply(false)
        }
      }
      return
    }
    when (wish) {
      "state" -> {
        answer.put("notifications", NotificationManagerCompat.from(activity).areNotificationsEnabled())
        answer.put("unrestricted", activity.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(activity.packageName))
        answer.put("secure", activity.getSystemService(KeyguardManager::class.java).isDeviceSecure)
        answer.put("asks_autostart", activity.packageManager.resolveActivity(AUTOSTART, 0) != null)
        answer.put("name", Settings.Global.getString(activity.contentResolver, "device_name") ?: Build.MODEL)
      }
      "bars" -> {
        answer.put("top", bars.first.toDouble())
        answer.put("bottom", bars.second.toDouble())
      }
      "notifications" -> allowRing()
      "battery" -> allowBackground()
      "autostart" -> runCatching { activity.startActivity(AUTOSTART) }
      "serve" -> LinkService.start(activity, seen = true)
      "opened" -> {
        answer.put("open", opened)
        opened = null
      }
    }
    invoke.resolve(answer)
  }

  private fun allowRing() {
    val asked = Build.VERSION.SDK_INT >= 33 && !refused
    if (asked) {
      // The system asks only twice. After that the user has to go to the settings.
      refused = true
      ActivityCompat.requestPermissions(activity, arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
    } else {
      activity.startActivity(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, activity.packageName))
    }
  }

  @SuppressLint("BatteryLife")
  private fun allowBackground() {
    activity.startActivity(Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:${activity.packageName}")))
  }

  companion object {
    /** Where a notification leads, until the page has gone there. */
    @Volatile var opened: String? = null
    /** Height of the bars of the system above and below the page. */
    @Volatile var bars = Pair(0f, 0f)
    private var refused = false
    /** Page of the system on phones of Xiaomi. */
    private val AUTOSTART = Intent().setClassName("com.miui.securitycenter", "com.miui.permcenter.autostart.AutoStartManagementActivity")
  }
}

package dev.tomo.phone

import android.content.Intent
import android.os.Bundle
import android.view.View
import android.webkit.WebView
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

class MainActivity : TauriActivity() {
  private var page: WebView? = null

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    page = webView
  }

  override fun onDestroy() {
    CallService.end(this)
    page = null
    super.onDestroy()
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    take(intent)
    // The page lies below the bars of the system and keeps clear of them itself. The keyboard makes it
    // smaller.
    val root = findViewById<View>(android.R.id.content)
    ViewCompat.setOnApplyWindowInsetsListener(root) { view, insets ->
      val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
      val keyboard = insets.getInsets(WindowInsetsCompat.Type.ime()).bottom
      view.setPadding(bars.left, 0, bars.right, keyboard)
      val density = resources.displayMetrics.density
      SystemPlugin.bars = Pair(bars.top / density, if (keyboard > 0) 0f else bars.bottom / density)
      WindowInsetsCompat.CONSUMED
    }
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    take(intent)
  }

  override fun onResume() {
    super.onResume()
    CallService.resumeRoute()
    LinkService.start(this, seen = true)
  }

  override fun onPause() {
    super.onPause()
    // Wry pauses Web Audio here, even when a microphone service is running.
    if (CallService.active) page?.onResume()
    LinkService.start(this, seen = false)
  }

  /** Keeps what a notification leads to until the page asks. */
  private fun take(intent: Intent?) {
    val open = intent?.getStringExtra("open") ?: return
    intent.removeExtra("open")
    SystemPlugin.opened = open
  }
}

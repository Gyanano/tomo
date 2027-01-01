package dev.tomo.phone

/** The link to the computers, for the service. The page has one of its own. */
object Link {
  init { System.loadLibrary("tomo_phone_lib") }
  @JvmStatic external fun start(dir: String, chinese: Boolean)
  @JvmStatic external fun seen(seen: Boolean)
  @JvmStatic external fun next(): String
}

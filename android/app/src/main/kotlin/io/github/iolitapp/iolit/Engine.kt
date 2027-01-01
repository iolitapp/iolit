package io.github.iolitapp.iolit

/** The Rust engine, `crates/iolit-mobile/src/jni.rs`. */
object Engine {
    init {
        System.loadLibrary("iolit_mobile")
    }

    /** Takes [fd] over. Returns an empty string or what went wrong. */
    @JvmStatic external fun start(fd: Int, config: String): String
    @JvmStatic external fun stop()

    /** JSON, empty while the bypass is off. */
    @JvmStatic external fun status(): String

    /** JSON with the checked sites. Takes up to 40 seconds. */
    @JvmStatic external fun check(): String
    @JvmStatic external fun network(dns: String)

    /** Another strategy for [service]; returns its name. */
    @JvmStatic external fun next(service: String): String
}

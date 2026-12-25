package se.ferrite.browser.sync

/**
 * What the sync engine asks of the app (android/rust/src/sync_api.rs), with JSON as in
 * sync/src/data.rs. Called from the engine's threads: never call the engine from here and never
 * wait for the main thread.
 */
interface HostCallbacks {
    /** The database's random id. */
    fun instance(): String

    /** The data of the collections in [want] (a `Collections`), complete or an exception. */
    fun local(want: String): String

    /** Make all of [changes] in one transaction, or throw. */
    fun apply(changes: String)

    /** Pages sent to this device; keep them before returning. */
    fun received(pages: String)

    fun status(status: String)
}

/** JNI bindings to the sync engine in libferrite_android.so. */
object Native {
    val loaded: Boolean get() = se.ferrite.browser.adblock.Native.loaded

    /** Opens the engine kept in [dir]; 0 on failure. The handle lives as long as the process. */
    @JvmStatic external fun open(dir: String, name: String, callbacks: HostCallbacks): Long

    /** `{"ok": ..}` or `{"error": ..}`; see `Sync::call` in android/rust/src/sync.rs. Blocks. */
    @JvmStatic external fun call(handle: Long, method: String, args: String): String?
}

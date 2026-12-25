package se.ferrite.browser.sync

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.text.InputType
import android.text.format.DateUtils
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.Toast
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AlertDialog
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.preference.Preference
import androidx.preference.PreferenceCategory
import androidx.preference.PreferenceFragmentCompat
import androidx.preference.SwitchPreferenceCompat
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import se.ferrite.browser.R
import se.ferrite.browser.app

/** Settings > Sync: pairing, the paired devices and what is synced. */
class SyncActivity : AppCompatActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        setContentView(FrameLayout(this).apply { id = R.id.settings_container })
        ViewCompat.setOnApplyWindowInsetsListener(findViewById(R.id.settings_container)) { v, insets ->
            val b = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
            v.setPadding(b.left, b.top, b.right, b.bottom)
            WindowInsetsCompat.CONSUMED
        }
        title = getString(R.string.sync_title)
        if (savedInstanceState == null) {
            supportFragmentManager.beginTransaction().replace(R.id.settings_container, Fragment()).commit()
        }
    }

    class Fragment : PreferenceFragmentCompat() {
        private val observer = { showDevices() }

        private val scanner = registerForActivityResult(ScanContract()) { r -> r.contents?.let { pair(it) } }

        private val camera = registerForActivityResult(ActivityResultContracts.RequestPermission()) { ok ->
            if (ok) scan() else toast(getString(R.string.sync_camera_needed))
        }

        private val notifications = registerForActivityResult(ActivityResultContracts.RequestPermission()) { ok ->
            if (!ok) toast(getString(R.string.sync_notifications_needed))
        }

        override fun onCreatePreferences(savedInstanceState: Bundle?, rootKey: String?) {
            setPreferencesFromResource(R.xml.sync_preferences, rootKey)
            val ctx = requireContext()
            val settings = ctx.app.settings
            if (!SyncManager.available) {
                preferenceScreen.removeAll()
                preferenceScreen.addPreference(Preference(ctx).apply { summary = getString(R.string.sync_unavailable) })
                return
            }
            find("sync_scan").apply {
                isVisible = ctx.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)
                setOnPreferenceClickListener {
                    if (ContextCompat.checkSelfPermission(ctx, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
                        scan()
                    } else {
                        camera.launch(Manifest.permission.CAMERA)
                    }
                    true
                }
            }
            find("sync_code").setOnPreferenceClickListener {
                enterCode()
                true
            }
            find("sync_now").setOnPreferenceClickListener {
                SyncManager.syncNow()
                toast(getString(if (SyncManager.paired) R.string.sync_now_started else R.string.sync_no_devices))
                true
            }
            collectionSwitches().forEach { s ->
                s.setOnPreferenceChangeListener { preference, value ->
                    (preference as SwitchPreferenceCompat).isChecked = value as Boolean
                    val (bookmarks, history, tabs, shared) = collectionSwitches().map { it.isChecked }
                    SyncManager.setCollections(Collections(bookmarks, history, tabs, shared))
                    true
                }
            }
            SyncManager.collections { result ->
                val c = result.getOrNull() ?: return@collections
                val values = listOf(c.bookmarks, c.history, c.tabs, c.settings)
                collectionSwitches().zip(values).forEach { (s, on) ->
                    s.isChecked = on
                    // Off until read: a change writes all four.
                    s.isEnabled = true
                }
            }
            findPreference<SwitchPreferenceCompat>("sync_background")?.setOnPreferenceChangeListener { _, value ->
                settings.backgroundReceive = value as Boolean
                if (value && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
                    ContextCompat.checkSelfPermission(ctx, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
                ) {
                    notifications.launch(Manifest.permission.POST_NOTIFICATIONS)
                }
                SyncManager.reload()
                true
            }
        }

        override fun onStart() {
            super.onStart()
            if (!SyncManager.available) return
            SyncManager.observe(observer)
            showDevices()
            SyncManager.reload()
        }

        override fun onStop() {
            SyncManager.unobserve(observer)
            super.onStop()
        }

        private fun find(key: String): Preference = checkNotNull(findPreference(key))

        private fun collectionSwitches() = listOf("sync_bookmarks", "sync_history", "sync_tabs", "sync_settings")
            .map { find(it) as SwitchPreferenceCompat }

        private fun showDevices() {
            val ctx = context ?: return
            val list = findPreference<PreferenceCategory>("sync_devices") ?: return
            list.removeAll()
            val devices = SyncManager.devices
            if (devices.isEmpty()) {
                list.addPreference(Preference(ctx).apply { summary = getString(R.string.sync_no_devices); isSelectable = false })
                return
            }
            for (d in devices) {
                list.addPreference(Preference(ctx).apply {
                    title = d.name
                    summary = when {
                        d.connected && d.lastSync > 0 -> getString(R.string.sync_connected_synced, ago(d.lastSync))
                        d.connected -> getString(R.string.sync_connected)
                        d.lastSync > 0 -> getString(R.string.sync_last_synced, ago(d.lastSync))
                        else -> getString(R.string.sync_never)
                    }
                    setOnPreferenceClickListener {
                        confirmRemove(d)
                        true
                    }
                })
            }
        }

        private fun ago(at: Long) = DateUtils.getRelativeTimeSpanString(at, System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS)

        private fun confirmRemove(d: Device) {
            AlertDialog.Builder(requireContext())
                .setTitle(getString(R.string.sync_remove_title, d.name))
                .setMessage(R.string.sync_remove_message)
                .setPositiveButton(R.string.sync_remove) { _, _ -> SyncManager.forget(d.id) }
                .setNegativeButton(R.string.sync_cancel, null)
                .show()
        }

        private fun scan() {
            scanner.launch(
                ScanOptions()
                    .setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                    .setPrompt(getString(R.string.sync_scan_prompt))
                    .setBeepEnabled(false)
                    .setOrientationLocked(false),
            )
        }

        private fun enterCode() {
            val input = EditText(requireContext()).apply {
                hint = getString(R.string.sync_code_hint)
                inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
                setSingleLine()
            }
            AlertDialog.Builder(requireContext())
                .setTitle(R.string.sync_enter_code)
                .setView(input)
                .setPositiveButton(R.string.sync_pair) { _, _ -> pair(input.text.toString()) }
                .setNegativeButton(R.string.sync_cancel, null)
                .show()
        }

        private fun pair(code: String) {
            val ctx = requireContext().applicationContext
            toast(getString(R.string.sync_pairing))
            SyncManager.pair(code) { result ->
                val text = result.fold(
                    { ctx.getString(R.string.sync_paired_with, it.name) },
                    { ctx.getString(R.string.sync_pair_failed, it.message.orEmpty()) },
                )
                Toast.makeText(ctx, text, Toast.LENGTH_LONG).show()
            }
        }

        private fun toast(text: String) = Toast.makeText(requireContext(), text, Toast.LENGTH_SHORT).show()
    }
}

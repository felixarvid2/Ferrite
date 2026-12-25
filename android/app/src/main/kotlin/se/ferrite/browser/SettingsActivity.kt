package se.ferrite.browser

import android.content.Intent
import android.content.SharedPreferences
import android.os.Bundle
import android.widget.EditText
import android.widget.Toast
import androidx.activity.enableEdgeToEdge
import androidx.appcompat.app.AlertDialog
import androidx.appcompat.app.AppCompatActivity
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.preference.EditTextPreference
import androidx.preference.ListPreference
import androidx.preference.Preference
import androidx.preference.PreferenceFragmentCompat
import androidx.preference.SwitchPreferenceCompat
import se.ferrite.browser.adblock.AdBlocker
import se.ferrite.browser.sync.SyncActivity
import java.text.DateFormat
import java.util.Date

class SettingsActivity : AppCompatActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        setContentView(android.widget.FrameLayout(this).apply { id = R.id.settings_container })
        ViewCompat.setOnApplyWindowInsetsListener(findViewById(R.id.settings_container)) { v, insets ->
            val b = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
            v.setPadding(b.left, b.top, b.right, b.bottom)
            WindowInsetsCompat.CONSUMED
        }
        title = getString(R.string.settings)
        if (savedInstanceState == null) {
            supportFragmentManager.beginTransaction().replace(R.id.settings_container, Fragment()).commit()
        }
    }

    class Fragment : PreferenceFragmentCompat() {
        /** Settings can change under the screen: sync applies another device's. */
        private val synced = SharedPreferences.OnSharedPreferenceChangeListener { _, _ -> showShared() }

        private fun showShared() {
            val s = context?.app?.settings?.shared() ?: return
            findPreference<ListPreference>(Settings.SEARCH_ENGINE)?.value = s.searchEngine
            findPreference<EditTextPreference>(Settings.HOMEPAGE)?.text = s.homepage
            findPreference<SwitchPreferenceCompat>(Settings.ADBLOCK)?.isChecked = s.adblock
        }

        override fun onStart() {
            super.onStart()
            showShared()
            requireContext().app.settings.prefs.registerOnSharedPreferenceChangeListener(synced)
        }

        override fun onStop() {
            requireContext().app.settings.prefs.unregisterOnSharedPreferenceChangeListener(synced)
            super.onStop()
        }

        override fun onCreatePreferences(savedInstanceState: Bundle?, rootKey: String?) {
            setPreferencesFromResource(R.xml.preferences, rootKey)
            val ctx = requireContext()
            val settings = ctx.app.settings

            findPreference<Preference>("sync")?.setOnPreferenceClickListener {
                startActivity(Intent(ctx, SyncActivity::class.java))
                true
            }
            findPreference<Preference>("exceptions")?.apply {
                fun summarize() {
                    val n = settings.exceptions.size
                    summary = if (n == 0) getString(R.string.settings_exceptions_none)
                    else resources.getQuantityString(R.plurals.settings_exceptions_count, n, n)
                }
                summarize()
                setOnPreferenceClickListener {
                    showExceptions(settings) { summarize() }
                    true
                }
            }
            findPreference<Preference>("lists")?.apply {
                fun summarize() {
                    val (n, oldest) = AdBlocker.cacheInfo(ctx)
                    summary = when {
                        !AdBlocker.available -> getString(R.string.settings_lists_unavailable)
                        n == 0 -> getString(R.string.settings_lists_none)
                        else -> resources.getQuantityString(
                            R.plurals.settings_lists_status,
                            n,
                            n,
                            DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(oldest)),
                        )
                    }
                }
                summarize()
                setOnPreferenceClickListener {
                    ctx.app.refreshLists(force = true)
                    Toast.makeText(ctx, R.string.settings_lists_updating, Toast.LENGTH_SHORT).show()
                    true
                }
            }
            findPreference<Preference>("permissions")?.setOnPreferenceClickListener {
                ctx.app.db.clearPermissions()
                Toast.makeText(ctx, R.string.settings_permissions_reset, Toast.LENGTH_SHORT).show()
                true
            }
            findPreference<Preference>("clear")?.setOnPreferenceClickListener {
                val checked = booleanArrayOf(true, true, true, false)
                AlertDialog.Builder(ctx).setTitle(R.string.settings_clear_data)
                    .setMultiChoiceItems(BrowsingData.labels.map(ctx::getString).toTypedArray(), checked) { _, i, on -> checked[i] = on }
                    .setPositiveButton(R.string.clear) { _, _ ->
                        BrowsingData.clear(ctx, checked)
                        Toast.makeText(ctx, R.string.data_cleared, Toast.LENGTH_SHORT).show()
                    }
                    .setNegativeButton(R.string.cancel, null).show()
                true
            }
            findPreference<Preference>("about")?.setOnPreferenceClickListener {
                startActivity(Intent(ctx, AboutActivity::class.java))
                true
            }
            findPreference<androidx.preference.EditTextPreference>("homepage")?.setOnBindEditTextListener {
                it.setSingleLine()
                it.inputType = android.text.InputType.TYPE_TEXT_VARIATION_URI
            }
        }

        private fun showExceptions(settings: Settings, changed: () -> Unit) {
            val ctx = requireContext()
            val sites = settings.exceptions.sorted().toTypedArray()
            val remove = BooleanArray(sites.size)
            val b = AlertDialog.Builder(ctx).setTitle(R.string.settings_exceptions)
            if (sites.isEmpty()) b.setMessage(R.string.exceptions_empty)
            else b.setMultiChoiceItems(sites, remove) { _, i, on -> remove[i] = on }
            b.setNeutralButton(R.string.exceptions_add_site) { _, _ ->
                val input = EditText(ctx).apply { setHint(R.string.exceptions_hint); setSingleLine() }
                AlertDialog.Builder(ctx).setTitle(R.string.exceptions_add_site).setView(input)
                    .setPositiveButton(R.string.exceptions_add) { _, _ ->
                        val key = Urls.normalizeSite(input.text.toString())
                        if (key == null) Toast.makeText(ctx, R.string.exceptions_invalid, Toast.LENGTH_SHORT).show() else settings.addException(key)
                        changed()
                    }.setNegativeButton(R.string.cancel, null).show()
            }
            if (sites.isNotEmpty()) {
                b.setPositiveButton(R.string.exceptions_remove_checked) { _, _ ->
                    settings.exceptions = settings.exceptions - sites.filterIndexed { i, _ -> remove[i] }.toSet()
                    changed()
                }
            }
            b.setNegativeButton(R.string.close, null).show()
        }
    }
}

package se.ferrite.browser.sync

import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.ComponentName
import android.content.Context
import se.ferrite.browser.app

/** "Receive pages in the background": connects briefly about every 15 minutes on an unmetered network. */
class SyncJobService : JobService() {
    override fun onStartJob(params: JobParameters): Boolean {
        if (!SyncManager.available || !app.settings.backgroundReceive) return false
        SyncManager.syncOnce(TIMEOUT_MS) {
            SyncManager.deliver()
            jobFinished(params, false)
        }
        return true
    }

    override fun onStopJob(params: JobParameters): Boolean {
        SyncManager.cancelSyncOnce()
        return false
    }

    companion object {
        private const val ID = 4765
        private const val PERIOD_MS = 15 * 60 * 1000L
        private const val TIMEOUT_MS = 20_000L

        fun schedule(ctx: Context, wanted: Boolean) {
            val scheduler = ctx.getSystemService(JobScheduler::class.java)
            if (!wanted) {
                scheduler.cancel(ID)
            } else if (scheduler.getPendingJob(ID) == null) {
                // Scheduling again would restart the period.
                scheduler.schedule(
                    JobInfo.Builder(ID, ComponentName(ctx, SyncJobService::class.java))
                        .setPeriodic(PERIOD_MS)
                        .setRequiredNetworkType(JobInfo.NETWORK_TYPE_UNMETERED)
                        .setPersisted(true)
                        .build(),
                )
            }
        }
    }
}

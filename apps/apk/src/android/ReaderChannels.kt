package app.milestones

import app.tauri.plugin.Channel
import app.tauri.plugin.Invoke

internal object ReaderChannels {
    @JvmStatic
    fun bind(invoke: Invoke): Channel =
        requireNotNull(invoke.parseArgs(cls = ReaderPlugin.Binding::class.java).events)
}

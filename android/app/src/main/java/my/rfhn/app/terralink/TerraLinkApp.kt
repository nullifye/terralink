package my.rfhn.app.terralink

import android.app.Application
import my.rfhn.app.terralink.core.NodeRepository
import my.rfhn.app.terralink.core.Updater
import my.rfhn.app.terralink.service.Notifications

class TerraLinkApp : Application() {
    override fun onCreate() {
        super.onCreate()
        Notifications.createChannels(this)
        NodeRepository.init(this)
        Updater.init(this)
    }
}

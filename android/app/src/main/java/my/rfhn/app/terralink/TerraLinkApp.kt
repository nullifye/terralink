package my.rfhn.app.terralink

import android.app.Application
import my.rfhn.app.terralink.core.AlertCenter
import my.rfhn.app.terralink.core.BackgroundHealth
import my.rfhn.app.terralink.core.NodeRepository
import my.rfhn.app.terralink.core.ServiceLog
import my.rfhn.app.terralink.core.Updater
import my.rfhn.app.terralink.quickshare.QuickShareModel
import my.rfhn.app.terralink.service.Notifications

class TerraLinkApp : Application() {
    override fun onCreate() {
        super.onCreate()
        Notifications.createChannels(this)
        ServiceLog.init(this)
        NodeRepository.init(this)
        AlertCenter.init(this)
        BackgroundHealth.refresh(this)
        Updater.init(this)
        QuickShareModel.init(this)
    }
}

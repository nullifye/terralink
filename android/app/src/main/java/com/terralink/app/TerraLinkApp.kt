package com.terralink.app

import android.app.Application
import com.terralink.app.core.NodeRepository
import com.terralink.app.service.Notifications

class TerraLinkApp : Application() {
    override fun onCreate() {
        super.onCreate()
        Notifications.createChannels(this)
        NodeRepository.init(this)
    }
}

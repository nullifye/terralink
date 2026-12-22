package my.rfhn.app.terralink.ui

import android.Manifest
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.view.KeyEvent
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.foundation.layout.padding
import androidx.compose.ui.unit.dp
import androidx.core.content.IntentCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import my.rfhn.app.terralink.core.AlertCenter
import my.rfhn.app.terralink.core.BackgroundHealth
import my.rfhn.app.terralink.core.Channel
import my.rfhn.app.terralink.core.NodeRepository
import my.rfhn.app.terralink.core.OemBrand
import my.rfhn.app.terralink.core.StartCause
import my.rfhn.app.terralink.quickshare.QuickShareModel
import my.rfhn.app.terralink.service.Notifications
import my.rfhn.app.terralink.service.RestartReceiver
import my.rfhn.app.terralink.service.TerraLinkService

sealed interface Screen {
    data object Radar : Screen
    data class Chat(val channel: Channel) : Screen
    data object Settings : Screen
    data object QuickShare : Screen
    data object Sos : Screen
    data object Diagnostics : Screen
    /** What is ready and what's missing; `back` is where Done goes. */
    data class SetupCheck(val back: Screen) : Screen
}

class MainActivity : ComponentActivity() {
    private var screen by mutableStateOf<Screen>(Screen.Radar)
    private var onboarded by mutableStateOf(false)

    private val permissionLauncher =
        registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
            // Start regardless: the node works without BLE/mic; features degrade gracefully.
            TerraLinkService.start(this, StartCause.APP)
            askedPermissions = true
        }

    /** The first start waits for the permission prompts; later returns to the app don't. */
    private var askedPermissions = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        onboarded = NodeRepository.hasIdentity()
        if (onboarded) {
            requestPermissionsAndStart()
            // Upgrading from a build without it: show the setup check once.
            if (savedInstanceState == null && NodeRepository.firstSetupCheck()) screen = Screen.SetupCheck(Screen.Radar)
        }
        handleIntent(intent)
        setContent {
            TerraLinkTheme {
                Box(Modifier.fillMaxSize().background(tl.bg).safeDrawingPadding()) {
                    App()
                    val guideDue by BackgroundHealth.guideDue.collectAsStateWithLifecycle()
                    val stoppedAt by BackgroundHealth.stoppedAt.collectAsStateWithLifecycle()
                    if (guideDue) OemBrand.current()?.let { OemGuideSheet(it, stoppedAt) { BackgroundHealth.guideClosed() } }
                    // During a call the bottom holds the call controls, so errors show at the top instead.
                    val inCall = NodeRepository.call.collectAsStateWithLifecycle().value != null
                    ErrorBanner(
                        if (inCall) Modifier.align(Alignment.TopCenter).padding(top = 8.dp)
                        else Modifier.align(Alignment.BottomCenter).padding(bottom = 64.dp)
                    )
                    val alerts by AlertCenter.alerts.collectAsStateWithLifecycle()
                    alerts.firstOrNull()?.let { a ->
                        if (inCall) AlertBanner(a, Modifier.align(Alignment.TopCenter))
                        else AlertScreen(a, more = alerts.size - 1) { screen = Screen.Chat(Channel.Peer(a.peerId)) }
                    }
                    if (onboarded && !inCall && alerts.isEmpty() && screen != Screen.QuickShare) {
                        QuickShareBanner(Modifier.align(Alignment.TopCenter)) { screen = Screen.QuickShare }
                    }
                }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleIntent(intent)
    }

    override fun onStart() {
        super.onStart()
        NodeRepository.uiVisible = true
        NodeRepository.screenShown()
        QuickShareModel.setAppVisible(true)
        my.rfhn.app.terralink.core.Updater.checkIfDue()
        // The service ended while the app was away.
        if (askedPermissions && !NodeRepository.running.value) RestartReceiver.startIfWanted(this, StartCause.APP)
    }

    override fun onResume() {
        super.onResume()
        BackgroundHealth.refresh(this)
    }

    override fun onStop() {
        NodeRepository.uiVisible = false
        AlertCenter.uiHidden()
        QuickShareModel.setAppVisible(false)
        super.onStop()
    }

    /** Any volume key quiets a sounding alert, as it does a ringing phone. */
    override fun onKeyDown(keyCode: Int, event: KeyEvent?): Boolean {
        val volume = keyCode == KeyEvent.KEYCODE_VOLUME_DOWN || keyCode == KeyEvent.KEYCODE_VOLUME_UP
        return (volume && AlertCenter.hush()) || super.onKeyDown(keyCode, event)
    }

    private fun handleIntent(intent: Intent?) {
        intent ?: return
        if (intent.getBooleanExtra(Notifications.EXTRA_ACCEPT_CALL, false)) {
            intent.removeExtra(Notifications.EXTRA_ACCEPT_CALL)
            NodeRepository.acceptCall()
        }
        intent.getStringExtra(Notifications.EXTRA_CHANNEL)?.let { key ->
            intent.removeExtra(Notifications.EXTRA_CHANNEL)
            screen = Screen.Chat(Channel.fromKey(key))
        }
        if (intent.getBooleanExtra(Notifications.EXTRA_SHARE, false)) {
            intent.removeExtra(Notifications.EXTRA_SHARE)
            screen = Screen.QuickShare
            IntentCompat.getParcelableArrayListExtra(intent, ShareActivity.EXTRA_FILES, Uri::class.java)?.let {
                intent.removeExtra(ShareActivity.EXTRA_FILES)
                QuickShareModel.receiveShared(it)
            }
            intent.getStringExtra(ShareActivity.EXTRA_TEXT)?.let {
                intent.removeExtra(ShareActivity.EXTRA_TEXT)
                QuickShareModel.pickText(it)
            }
        }
    }

    private fun requestPermissionsAndStart() {
        val perms = buildList {
            add(Manifest.permission.RECORD_AUDIO)
            if (Build.VERSION.SDK_INT >= 31) {
                add(Manifest.permission.BLUETOOTH_SCAN)
                add(Manifest.permission.BLUETOOTH_ADVERTISE)
                add(Manifest.permission.BLUETOOTH_CONNECT)
            }
            if (Build.VERSION.SDK_INT >= 33) {
                add(Manifest.permission.NEARBY_WIFI_DEVICES)
                add(Manifest.permission.POST_NOTIFICATIONS)
            } else {
                add(Manifest.permission.ACCESS_FINE_LOCATION)
            }
        }
        permissionLauncher.launch(perms.toTypedArray())
    }

    @Composable
    private fun App() {
        val call by NodeRepository.call.collectAsStateWithLifecycle()
        if (!onboarded) {
            OnboardingScreen { name ->
                NodeRepository.setDisplayName(name)
                onboarded = true
                // After the permission prompts, show what is ready and what still needs a hand.
                if (NodeRepository.firstSetupCheck()) screen = Screen.SetupCheck(Screen.Radar)
                requestPermissionsAndStart()
            }
            return
        }
        val c = call
        if (c != null) {
            CallScreen(c)
            return
        }
        when (val s = screen) {
            Screen.Radar -> RadarScreen(
                onOpen = { screen = Screen.Chat(it) },
                onSettings = { screen = Screen.Settings },
                onQuickShare = { screen = Screen.QuickShare },
                onSos = { screen = Screen.Sos },
            )
            Screen.Sos -> {
                BackHandler { screen = Screen.Radar }
                SosScreen(onBack = { screen = Screen.Radar })
            }
            // Has steps of its own to go back through.
            Screen.QuickShare -> QuickShareScreen(onBack = { screen = Screen.Radar })
            is Screen.Chat -> {
                BackHandler { screen = Screen.Radar }
                ChatScreen(s.channel, onBack = { screen = Screen.Radar })
            }
            Screen.Settings -> {
                BackHandler { screen = Screen.Radar }
                SettingsScreen(
                    onBack = { screen = Screen.Radar },
                    onDiagnostics = { screen = Screen.Diagnostics },
                    onSetupCheck = { screen = Screen.SetupCheck(Screen.Settings) },
                    onQuit = {
                        TerraLinkService.quit(this)
                        QuickShareModel.shutdown()
                        finishAndRemoveTask()
                    },
                )
            }
            Screen.Diagnostics -> {
                BackHandler { screen = Screen.Settings }
                DiagnosticsScreen(onBack = { screen = Screen.Settings })
            }
            is Screen.SetupCheck -> {
                BackHandler { screen = s.back }
                SetupCheckScreen(onDone = { screen = s.back })
            }
        }
    }
}

package dev.adbwire.adbwire

import android.net.ConnectivityManager
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.provider.Settings
import android.net.Uri
import android.os.SystemClock
import android.system.Os
import java.io.File
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Proxy
import java.net.Socket
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine

// Discovery remains passive. Only an explicit, separate action can test TCP.
class MainActivity : FlutterActivity(), DiscoveryApi {
    private val main = Handler(Looper.getMainLooper())
    private var active: Probe? = null
    private var candidate: DebugEndpoint? = null
    private var socket: Socket? = null
    private var socketGeneration: Long? = null

    private fun invalidateEndpoint() {
        candidate = null
        socket?.let { runCatching { it.close() } }
    }
    private val eventsScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private lateinit var monitor: NetworkMonitor
    private var approvalEvents: ApprovalEvents? = null
    private var enrollmentEvents: EnrollmentEvents? = null
    private var updateEvents: UpdateEvents? = null
    private val updater by lazy { ReleaseUpdater(this) }
    private var pendingEnrollmentLink: String? = null
    private var lastApproval: String? = null
    private val approvalPoller = object : Runnable {
        override fun run() {
            val pending = DeviceAgent.pendingApproval()
            if (pending != lastApproval) {
                lastApproval = pending
                eventsScope.launch {
                    runCatching { approvalEvents?.approvalChanged(pending) }
                }
            }
            main.postDelayed(this, 500)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        handleEnrollmentIntent(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleEnrollmentIntent(intent)
    }

    private fun handleEnrollmentIntent(intent: Intent?) {
        val data = intent?.data ?: return
        if (data.scheme != "adbwire" || data.host != "enroll") return
        val link = data.toString()
        if (link.isEmpty() || link.length > 4096) return
        pendingEnrollmentLink = link
        val sink = enrollmentEvents
        if (sink != null) {
            eventsScope.launch {
                runCatching { sink.linkChanged(link) }
            }
        }
    }

    override fun onStart() {
        super.onStart()
        monitor.start()
        main.removeCallbacks(approvalPoller)
        main.post(approvalPoller)
    }

    override fun onPause() {
        if (demoOpened) NativeCore.demo(DemoAction.LEAVE.raw, 0, SystemClock.elapsedRealtime())
        invalidateEndpoint()
        active?.finish(false)
        super.onPause()
    }

    override fun onStop() {
        main.removeCallbacks(approvalPoller)
        monitor.stop()
        active?.finish(false)
        super.onStop()
    }

    private val preferences by lazy { getSharedPreferences("appearance", MODE_PRIVATE) }

    override fun readTheme(): String = preferences.getString("theme", null) ?: "system"

    override fun saveTheme(mode: String) {
        require(mode in setOf("system", "light", "dark"))
        preferences.edit().putString("theme", mode).apply()
    }

    override fun buildInfo(): String {
        val version = packageManager.getPackageInfo(packageName, 0).versionName
        return "Android $version · Rust ${NativeCore.version()}"
    }

    override fun appVersion(): String =
        packageManager.getPackageInfo(packageName, 0).versionName.orEmpty()

    override suspend fun installUpdate(
        tag: String,
        assetName: String,
        sha256: String,
        expectedSize: Long
    ): UpdateInstallResult = withContext(Dispatchers.IO) {
        updater.install(tag, assetName, sha256, expectedSize) { downloaded, total ->
            eventsScope.launch {
                runCatching { updateEvents?.progress(downloaded, total) }
            }
        }
    }

    override fun openInstallPermissionSettings(): Boolean {
        val intent = Intent(
            Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
            Uri.parse("package:$packageName")
        ).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        return try {
            startActivity(intent)
            true
        } catch (_: ActivityNotFoundException) {
            false
        } catch (_: SecurityException) {
            false
        }
    }

    override fun networkSnapshot(): NetworkSnapshot = try {
        monitor.snapshot()
    } catch (_: SecurityException) {
        throw FlutterError("network-denied")
    }

    override fun wirelessDebuggingState(): WirelessDebuggingState = try {
        when (Settings.Global.getInt(contentResolver, "adb_wifi_enabled", -1)) {
            1 -> WirelessDebuggingState.ENABLED
            0 -> WirelessDebuggingState.DISABLED
            else -> WirelessDebuggingState.UNKNOWN
        }
    } catch (_: SecurityException) {
        WirelessDebuggingState.UNKNOWN
    }

    override suspend fun adbdStatus(): AdbdStatus = withContext(Dispatchers.IO) {
        val port = localAdbdPort(this@MainActivity)
        if (port != null) {
            val reachable = try {
                Socket(Proxy.NO_PROXY).use { socket ->
                    socket.tcpNoDelay = true
                    socket.connect(
                        InetSocketAddress(InetAddress.getLoopbackAddress(), port),
                        400
                    )
                    true
                }
            } catch (_: Exception) {
                false
            }
            return@withContext AdbdStatus(
                if (reachable) AdbdState.RUNNING else AdbdState.STOPPED,
                port.toLong(),
                true
            )
        }
        when (wirelessDebuggingState()) {
            WirelessDebuggingState.DISABLED -> AdbdStatus(AdbdState.STOPPED, null, false)
            WirelessDebuggingState.UNKNOWN -> AdbdStatus(AdbdState.UNKNOWN, null, false)
            WirelessDebuggingState.ENABLED -> AdbdStatus(AdbdState.UNKNOWN, null, false)
        }
    }

    override fun openWirelessDebuggingSettings(): Boolean {
        val candidates = listOf(
            Intent("android.settings.WIRELESS_DEBUGGING"),
            Intent(Settings.ACTION_APPLICATION_DEVELOPMENT_SETTINGS)
        )
        for (intent in candidates) {
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            try {
                startActivity(intent)
                return true
            } catch (_: ActivityNotFoundException) {
            } catch (_: SecurityException) {
            }
        }
        return false
    }

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        val events = NetworkEvents(flutterEngine.dartExecutor.binaryMessenger)
        approvalEvents = ApprovalEvents(flutterEngine.dartExecutor.binaryMessenger)
        enrollmentEvents = EnrollmentEvents(flutterEngine.dartExecutor.binaryMessenger)
        updateEvents = UpdateEvents(flutterEngine.dartExecutor.binaryMessenger)
        monitor = NetworkMonitor(getSystemService(CONNECTIVITY_SERVICE) as ConnectivityManager) { value ->
            if (value == null || (candidate?.generation ?: socketGeneration)?.let { it != value.generation } == true) {
                invalidateEndpoint()
            }
            eventsScope.launch {
                // Dart can detach between scheduling a change and delivery.
                runCatching { events.changed(value) }
            }
        }
        DiscoveryApi.setUp(flutterEngine.dartExecutor.binaryMessenger, this)
    }

    override fun cleanUpFlutterEngine(flutterEngine: FlutterEngine) {
        bootstrapContinuation = null
        main.removeCallbacks(approvalPoller)
        approvalEvents = null
        enrollmentEvents = null
        updateEvents = null
        lastApproval = null
        invalidateEndpoint()
        active?.finish(false)
        monitor.stop()
        eventsScope.cancel()
        DiscoveryApi.setUp(flutterEngine.dartExecutor.binaryMessenger, null)
        super.cleanUpFlutterEngine(flutterEngine)
    }

    private var demoOpened = false

    override fun demo(action: DemoAction, revision: Long): DemoSnapshot {
        if (action != DemoAction.LEAVE &&
            !lifecycle.currentState.isAtLeast(androidx.lifecycle.Lifecycle.State.RESUMED)) {
            throw FlutterError("demo-background")
        }
        demoOpened = action != DemoAction.LEAVE
        val data = NativeCore.demo(action.raw, revision, SystemClock.elapsedRealtime())
            ?: throw FlutterError("demo-unavailable")
        val phase = DemoPhase.ofRaw(data[0].toInt()) ?: throw FlutterError("demo-phase")
        return DemoSnapshot(phase, data[1], data[2])
    }

    override fun startTimer() {
        if (android.os.Build.VERSION.SDK_INT >= 33 &&
            checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS) !=
            android.content.pm.PackageManager.PERMISSION_GRANTED
        ) {
            requestPermissions(arrayOf(android.Manifest.permission.POST_NOTIFICATIONS), 1)
            TimerService.permissionMissing()
            return
        }
        TimerService.requestStart(this)
    }

    override fun stopTimer() = TimerService.requestStop(this)

    override fun timerSnapshot(): TimerSnapshot = TimerService.snapshot()

    private var bootstrapContinuation: kotlinx.coroutines.CancellableContinuation<Boolean>? = null

    override suspend fun importBootstrap(): Boolean = kotlinx.coroutines.suspendCancellableCoroutine { continuation ->
        if (bootstrapContinuation != null) {
            continuation.resume(false, null)
            return@suspendCancellableCoroutine
        }
        bootstrapContinuation = continuation
        continuation.invokeOnCancellation { bootstrapContinuation = null }
        try {
            startActivityForResult(
                Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                    addCategory(Intent.CATEGORY_OPENABLE)
                    type = "*/*"
                    putExtra(Intent.EXTRA_MIME_TYPES, arrayOf("application/json", "text/plain"))
                },
                9001
            )
        } catch (_: RuntimeException) {
            bootstrapContinuation = null
            continuation.resume(false, null)
        }
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode == 9001) {
            val continuation = bootstrapContinuation
            bootstrapContinuation = null
            val ok = if (resultCode == Activity.RESULT_OK && data?.data != null) {
                importBootstrapFile(data.data!!)
            } else false
            continuation?.resume(ok, null)
            return
        }
        super.onActivityResult(requestCode, resultCode, data)
    }

    private fun importBootstrapFile(uri: Uri): Boolean = try {
        val bytes = contentResolver.openInputStream(uri)?.use { input ->
            val output = java.io.ByteArrayOutputStream()
            val buffer = ByteArray(4096)
            var total = 0
            while (true) {
                val read = input.read(buffer)
                if (read <= 0) break
                total += read
                if (total > 64 * 1024) return false
                output.write(buffer, 0, read)
            }
            output.toByteArray()
        } ?: return false
        if (bytes.isEmpty()) return false
        val file = File(filesDir, "device-enroll.json")
        file.writeBytes(bytes)
        Os.chmod(file.absolutePath, 0b110000000)
        true
    } catch (_: Exception) {
        false
    }

    override suspend fun enrollDevice(): Boolean = withContext(Dispatchers.IO) {
        DeviceAgent.enroll(File(filesDir, "device-enroll.json"))
    }

    override suspend fun enrollBootstrapText(text: String): Boolean = withContext(Dispatchers.IO) {
        val bytes = text.toByteArray(Charsets.UTF_8)
        if (bytes.isEmpty() || bytes.size > 64 * 1024) return@withContext false
        val file = File(filesDir, "device-enroll.json")
        try {
            file.writeBytes(bytes)
            Os.chmod(file.absolutePath, 0b110000000)
        } catch (_: Exception) {
            return@withContext false
        }
        val ok = DeviceAgent.enroll(file)
        if (!ok) runCatching { file.delete() }
        ok
    }

    override fun takePendingEnrollmentLink(): String {
        val value = pendingEnrollmentLink ?: return ""
        pendingEnrollmentLink = null
        return value
    }

    override fun startDeviceAgent(): Boolean {
        if (android.os.Build.VERSION.SDK_INT >= 33 &&
            checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS) !=
                android.content.pm.PackageManager.PERMISSION_GRANTED
        ) {
            requestPermissions(arrayOf(android.Manifest.permission.POST_NOTIFICATIONS), 2)
            return false
        }
        return DeviceAgentService.requestStart(this)
    }

    override fun deviceAgentStartHint(): String {
        if (!File(filesDir, "device-agent.json").isFile) return "config"
        if (android.os.Build.VERSION.SDK_INT >= 33 &&
            checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS) !=
                android.content.pm.PackageManager.PERMISSION_GRANTED
        ) {
            return "permission"
        }
        if (!DeviceAgentService.notificationsEnabled(this)) return "notifications"
        return ""
    }

    override fun stopDeviceAgent() {
        DeviceAgentService.requestStop(this)
    }

    override fun deviceAgentRunning(): Boolean = DeviceAgent.isRunning()

    override fun deviceAgentState(): DeviceAgentStatus = DeviceAgent.status()

    override fun deviceAgentPendingApproval(): String = DeviceAgent.pendingApproval().orEmpty()

    override fun approveDeviceAgentHost(): Boolean = DeviceAgent.approveHost()

    override fun denyDeviceAgentHost(): Boolean = DeviceAgent.denyHost()

    private val agentConfigFile: File
        get() = File(filesDir, "device-agent.json")

    override fun pairedHosts(): List<PairedHost> =
        DeviceAgent.pairedHosts(agentConfigFile) ?: throw FlutterError("hosts-unavailable")

    override fun setHostPolicy(pinHex: String, policy: HostPolicy): Boolean =
        DeviceAgent.setHostPolicy(agentConfigFile, pinHex, policy)

    override suspend fun discover(pairing: Boolean): DiscoveryReport = kotlin.coroutines.suspendCoroutine { continuation ->
        check(active == null && socket == null) { "Discovery is busy" }
        candidate = null
        check(lifecycle.currentState.isAtLeast(androidx.lifecycle.Lifecycle.State.RESUMED)) {
            "Discovery requires a foreground activity"
        }
        val type = if (pairing) "_adb-tls-pairing._tcp." else "_adb-tls-connect._tcp."
        val probe = Probe(pairing, networkSnapshot().generation) { continuation.resumeWith(it) }
        active = probe
        probe.start(type)
    }

    override suspend fun checkLocalDebugging(): TcpResult {
        val expected = candidate ?: return TcpResult.STALE
        candidate = null
        val start = SystemClock.elapsedRealtime()
        if (start - expected.seenAt !in 0L..60000L ||
            networkSnapshot().generation != expected.generation) return TcpResult.STALE

        // Repeat passive discovery after consent. Neither Dart nor the caller supplies a target.
        discover(false)
        val fresh = candidate ?: return TcpResult.STALE
        candidate = null
        if (!fresh.sameEndpoint(expected) || networkSnapshot().generation != fresh.generation ||
            !lifecycle.currentState.isAtLeast(androidx.lifecycle.Lifecycle.State.RESUMED)) {
            return TcpResult.STALE
        }
        val connection = fresh.newSocket(
            getSystemService(CONNECTIVITY_SERVICE) as ConnectivityManager
        ) ?: return TcpResult.FAILED
        socketGeneration = fresh.generation
        socket = connection
        try {
            val result = withContext(Dispatchers.IO) {
                fresh.connectOnce(connection, start)
            }
            return if (networkSnapshot().generation == fresh.generation) result else TcpResult.STALE
        } finally {
            socketGeneration = null
            socket = null
            runCatching { connection.close() }
        }
    }

    private inner class Probe(
        val pairing: Boolean,
        val generation: Long,
        val callback: (Result<DiscoveryReport>) -> Unit
    ) :
        NsdManager.DiscoveryListener {
        private val nsd = getSystemService(NSD_SERVICE) as NsdManager
        private val seen = mutableSetOf<String>()
        private val timeout = Runnable {
            if (started) finish(true) else finish(false, "discovery-timeout")
        }
        private var started = false
        private var resolved: NsdServiceInfo? = null
        private var invalidated = false

        // API 30 uses the single-address NSD resolver. Resolution alone is passive.
        @Suppress("DEPRECATION")
        private fun report(): DiscoveryReport {
            val count = seen.size.toLong()
            val unresolved = DiscoveryReport(NativeCore.version(), count, false)
            if (count != 1L || invalidated) return unresolved
            val info = resolved ?: return unresolved
            val address = info.host ?: return unresolved
            if (info.port !in 1..65535) return unresolved

            val endpoint = DebugEndpoint(address, info.port, info.serviceName, generation)
            val matches = runCatching { endpoint.isLocal() }.getOrElse {
                if (it is SecurityException) throw FlutterError("discovery-denied")
                false
            }
            if (networkSnapshot().generation != generation) return unresolved
            if (matches && !pairing) candidate = endpoint
            return unresolved.copy(resolved = true, localPort = if (matches) info.port.toLong() else null)
        }

        fun start(type: String) {
            main.postDelayed(timeout, 5000)
            try {
                nsd.discoverServices(type, NsdManager.PROTOCOL_DNS_SD, this)
            } catch (_: SecurityException) {
                finish(false, "discovery-denied")
            } catch (_: RuntimeException) {
                finish(false)
            }
        }

        fun finish(success: Boolean, code: String = "discovery-unavailable") {
            if (active !== this) return
            active = null
            main.removeCallbacks(timeout)
            runCatching { nsd.stopServiceDiscovery(this) }
            if (success) callback(runCatching { report() })
            else callback(Result.failure(FlutterError(code)))
        }

        override fun onDiscoveryStarted(type: String) {
            main.post { started = true }
        }

        @Suppress("DEPRECATION")
        override fun onServiceFound(info: NsdServiceInfo) {
            main.post {
                if (active !== this || !seen.add(info.serviceName) || seen.size != 1) return@post
                try {
                    nsd.resolveService(info, resolver)
                } catch (_: SecurityException) {
                    finish(false, "discovery-denied")
                } catch (_: RuntimeException) {
                    invalidated = true
                    android.util.Log.w("AdbwireNsd", "Resolution request rejected")
                }
            }
        }

        // NsdManager keys outstanding operations by listener identity. Discovery
        // and resolution overlap, so they must not share a listener instance.
        private val resolver = object : NsdManager.ResolveListener {
            override fun onServiceResolved(info: NsdServiceInfo) {
                main.post {
                    if (active === this@Probe && info.serviceName in seen) resolved = info
                }
            }

            override fun onResolveFailed(info: NsdServiceInfo, code: Int) {
                main.post {
                    if (active === this@Probe) {
                        invalidated = true
                        android.util.Log.w("AdbwireNsd", "Resolution failed: $code")
                    }
                }
            }
        }

        override fun onStartDiscoveryFailed(type: String, code: Int) {
            main.post { finish(false) }
        }

        override fun onDiscoveryStopped(type: String) {
            main.post { finish(false) }
        }

        override fun onStopDiscoveryFailed(type: String, code: Int) {}
        override fun onServiceLost(info: NsdServiceInfo) {
            main.post {
                if (active === this && info.serviceName in seen) invalidated = true
            }
        }
    }
}

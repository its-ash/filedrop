package com.itsash.filedrop

import android.annotation.SuppressLint
import android.content.BroadcastReceiver
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.wifi.WifiManager
import android.net.wifi.WpsInfo
import android.net.wifi.p2p.WifiP2pConfig
import android.net.wifi.p2p.WifiP2pDevice
import android.net.wifi.p2p.WifiP2pGroup
import android.net.wifi.p2p.WifiP2pManager
import android.net.wifi.p2p.nsd.WifiP2pDnsSdServiceInfo
import android.net.wifi.p2p.nsd.WifiP2pDnsSdServiceRequest
import android.os.Build
import android.os.Environment
import android.os.FileUtils
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.provider.MediaStore
import android.provider.Settings
import android.util.Log
import io.flutter.plugin.common.EventChannel
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.io.File
import java.io.FileInputStream
import java.net.Inet4Address
import java.security.SecureRandom
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

class WifiDirectHandler(private val context: Context) :
    MethodChannel.MethodCallHandler,
    EventChannel.StreamHandler {

    companion object {
        private const val TAG = "FileDropWifiDirect"
        const val CHANNEL_NAME = "com.itsash.filedrop/wifi_direct"
        const val EVENTS_CHANNEL_NAME = "com.itsash.filedrop/wifi_direct_events"
        private const val SERVICE_TYPE = "_filedrop._tcp"
        private const val SERVICE_INSTANCE = "FileDrop"
        private const val PASS_CHARS = "ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789"
    }

    private val mainHandler = Handler(Looper.getMainLooper())
    private val ioExecutor = Executors.newSingleThreadExecutor()
    private val manager: WifiP2pManager? =
        context.getSystemService(Context.WIFI_P2P_SERVICE) as? WifiP2pManager
    private var p2pChannel: WifiP2pManager.Channel? = null

    private var eventSink: EventChannel.EventSink? = null
    private var discoveryReceiver: BroadcastReceiver? = null
    private var discoveryActive = false
    private var discoveryRefreshRunnable: Runnable? = null

    private val discoveredPeers = LinkedHashMap<String, WifiP2pDevice>()
    private val serviceRecords = LinkedHashMap<String, Map<String, String>>()

    private var wifiLock: WifiManager.WifiLock? = null
    private var wakeLock: PowerManager.WakeLock? = null

    private fun ensureChannel(): WifiP2pManager.Channel? {
        val mgr = manager ?: return null
        if (p2pChannel == null) {
            p2pChannel = mgr.initialize(context, context.mainLooper, null)
        }
        return p2pChannel
    }

    override fun onListen(arguments: Any?, events: EventChannel.EventSink?) {
        eventSink = events
        emitPeersSnapshot()
    }

    override fun onCancel(arguments: Any?) {
        eventSink = null
    }

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "getDeviceName" -> result.success(resolveDeviceName())
            "getWifiStatus" -> result.success(resolveWifiStatus())
            "isWifiEnabled" -> {
                val wm = context.getSystemService(Context.WIFI_SERVICE) as? WifiManager
                result.success(wm?.isWifiEnabled ?: false)
            }
            "openWifiPanel" -> openWifiPanel(result)
            "createGroup" -> {
                val deviceName = call.argument<String>("deviceName") ?: resolveDeviceName()
                val httpPort = call.argument<Int>("httpPort") ?: 53317
                val dataPort = call.argument<Int>("dataPort") ?: 0
                createGroup(deviceName, httpPort, dataPort, OnceResult(result, mainHandler))
            }
            "removeGroup" -> removeGroup(OnceResult(result, mainHandler))
            "startPeerDiscovery" -> startPeerDiscovery(OnceResult(result, mainHandler))
            "stopPeerDiscovery" -> {
                stopPeerDiscoveryInternal()
                result.success(null)
            }
            "connectToPeer" -> {
                val deviceAddress = call.argument<String>("deviceAddress") ?: ""
                val networkName = call.argument<String>("networkName")
                val passphrase = call.argument<String>("passphrase")
                connectToPeer(deviceAddress, networkName, passphrase, OnceResult(result, mainHandler))
            }
            "acquireTransferLock" -> {
                acquireTransferLock()
                result.success(null)
            }
            "releaseTransferLock" -> {
                releaseTransferLock()
                result.success(null)
            }
            "exportToDownloads" -> {
                val sourcePath = call.argument<String>("sourcePath")
                val fileName = call.argument<String>("fileName")
                if (sourcePath.isNullOrEmpty() || fileName.isNullOrEmpty()) {
                    result.error("INVALID_ARGS", "Missing sourcePath or fileName.", null)
                } else {
                    exportToDownloads(sourcePath, fileName, OnceResult(result, mainHandler))
                }
            }
            else -> result.notImplemented()
        }
    }

    private fun resolveDeviceName(): String {
        val globalName = try {
            Settings.Global.getString(context.contentResolver, Settings.Global.DEVICE_NAME)
        } catch (_: Exception) {
            null
        }
        if (!globalName.isNullOrBlank()) return globalName.trim()
        val manufacturer = Build.MANUFACTURER?.trim().orEmpty()
        val model = Build.MODEL?.trim().orEmpty()
        if (model.isEmpty()) return "Android Device"
        return if (manufacturer.isNotEmpty() && !model.startsWith(manufacturer, ignoreCase = true)) {
            "${manufacturer.replaceFirstChar { it.uppercase() }} $model"
        } else {
            model
        }
    }

    @SuppressLint("MissingPermission")
    private fun resolveWifiStatus(): Map<String, Any?> {
        val wm = context.getSystemService(Context.WIFI_SERVICE) as? WifiManager
        val cm = context.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
        val isEnabled = wm?.isWifiEnabled ?: false
        val is5Ghz = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
            wm?.is5GHzBandSupported ?: false
        } else {
            false
        }

        var wifiIp: String? = null
        var isConnected = false

        if (cm != null && isEnabled) {
            val candidateNetworks = buildList {
                cm.activeNetwork?.let { add(it) }
                @Suppress("DEPRECATION")
                cm.allNetworks.forEach { if (!contains(it)) add(it) }
            }
            for (net in candidateNetworks) {
                val caps = cm.getNetworkCapabilities(net) ?: continue
                if (!caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) continue
                val lp = cm.getLinkProperties(net) ?: continue
                val iface = lp.interfaceName?.lowercase().orEmpty()
                if (iface.startsWith("p2p") || iface.contains("p2p-")) continue

                for (la in lp.linkAddresses) {
                    val addr = la.address
                    if (addr is Inet4Address && !addr.isLoopbackAddress && !addr.isLinkLocalAddress) {
                        wifiIp = addr.hostAddress
                        isConnected = true
                        break
                    }
                }
                if (isConnected) break
            }
        }

        return mapOf(
            "isWifiEnabled" to isEnabled,
            "isWifiConnected" to isConnected,
            "wifiIp" to wifiIp,
            "is5GhzSupported" to is5Ghz,
        )
    }

    private fun openWifiPanel(result: MethodChannel.Result) {
        try {
            val action = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                Settings.Panel.ACTION_WIFI
            } else {
                Settings.ACTION_WIFI_SETTINGS
            }
            context.startActivity(Intent(action).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            result.success(null)
        } catch (e: Exception) {
            result.error("ERROR", "Could not open Wi-Fi settings.", e.message)
        }
    }

    @SuppressLint("MissingPermission")
    private fun createGroup(
        deviceName: String,
        httpPort: Int,
        dataPort: Int,
        result: OnceResult,
    ) {
        val mgr = manager
        val channel = ensureChannel()
        if (mgr == null || channel == null) {
            result.error("P2P_UNSUPPORTED", "Wi-Fi Direct is not available on this device.", null)
            return
        }
        val wm = context.getSystemService(Context.WIFI_SERVICE) as? WifiManager
        if (wm != null && !wm.isWifiEnabled) {
            result.error("WIFI_DISABLED", "Wi-Fi is turned off.", null)
            return
        }

        val prefer5Ghz = wm?.is5GHzBandSupported == true
        val ssid = buildDirectSsid(deviceName)
        val passphrase = generatePassphrase(16)

        val onCreated = {
            pollCreatedGroup(mgr, channel, deviceName, httpPort, dataPort, ssid, passphrase, result, 0)
        }

        try {
            mgr.clearLocalServices(channel, null)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                val band = if (prefer5Ghz) {
                    WifiP2pConfig.GROUP_OWNER_BAND_5GHZ
                } else {
                    WifiP2pConfig.GROUP_OWNER_BAND_AUTO
                }
                val config = WifiP2pConfig.Builder()
                    .setNetworkName(ssid)
                    .setPassphrase(passphrase)
                    .setGroupOperatingBand(band)
                    .enablePersistentMode(false)
                    .build()

                mgr.createGroup(
                    channel,
                    config,
                    object : WifiP2pManager.ActionListener {
                        override fun onSuccess() {
                            Log.i(TAG, "createGroup(5GHz=$prefer5Ghz) succeeded")
                            onCreated()
                        }

                        override fun onFailure(reasonCode: Int) {
                            Log.w(TAG, "createGroup(config) failed reason=$reasonCode; falling back to default")
                            createGroupDefault(mgr, channel, onCreated, result)
                        }
                    },
                )
            } else {
                createGroupDefault(mgr, channel, onCreated, result)
            }
        } catch (e: SecurityException) {
            result.error("PERMISSION_DENIED", "Missing permission for Wi-Fi Direct.", e.message)
        }
    }

    @SuppressLint("MissingPermission")
    private fun createGroupDefault(
        mgr: WifiP2pManager,
        channel: WifiP2pManager.Channel,
        onCreated: () -> Unit,
        result: OnceResult,
    ) {
        try {
            mgr.createGroup(
                channel,
                object : WifiP2pManager.ActionListener {
                    override fun onSuccess() {
                        onCreated()
                    }

                    override fun onFailure(reasonCode: Int) {
                        result.error(
                            reasonCodeToErrorCode(reasonCode),
                            "Failed to create Wi-Fi Direct group (${reasonName(reasonCode)}).",
                            reasonCode,
                        )
                    }
                },
            )
        } catch (e: SecurityException) {
            result.error("PERMISSION_DENIED", "Missing permission for Wi-Fi Direct.", e.message)
        }
    }

    @SuppressLint("MissingPermission")
    private fun pollCreatedGroup(
        mgr: WifiP2pManager,
        channel: WifiP2pManager.Channel,
        deviceName: String,
        httpPort: Int,
        dataPort: Int,
        fallbackSsid: String,
        fallbackPass: String,
        result: OnceResult,
        attempt: Int,
    ) {
        if (result.isDone()) return
        try {
            mgr.requestConnectionInfo(channel) { info ->
                val address = info?.groupOwnerAddress?.hostAddress
                if (info != null && info.groupFormed && !address.isNullOrEmpty()) {
                    mgr.requestGroupInfo(channel) { group: WifiP2pGroup? ->
                        val networkName = group?.networkName?.takeIf { it.isNotBlank() } ?: fallbackSsid
                        val passphrase = group?.passphrase?.takeIf { it.isNotBlank() } ?: fallbackPass
                        val freq = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                            group?.frequency ?: 0
                        } else {
                            0
                        }

                        registerLocalDnsSdService(
                            mgr = mgr,
                            channel = channel,
                            deviceName = deviceName,
                            httpPort = httpPort,
                            dataPort = dataPort,
                            networkName = networkName,
                            passphrase = passphrase,
                            frequency = freq,
                        )

                        result.success(
                            mapOf(
                                "address" to address,
                                "networkName" to networkName,
                                "passphrase" to passphrase,
                                "frequency" to freq,
                                "is5Ghz" to (freq >= 5000),
                            ),
                        )
                    }
                } else if (attempt >= 25) {
                    result.error("NO_GROUP_INFO", "Timed out waiting for Wi-Fi Direct group address.", null)
                } else {
                    mainHandler.postDelayed(
                        {
                            pollCreatedGroup(
                                mgr, channel, deviceName, httpPort, dataPort,
                                fallbackSsid, fallbackPass, result, attempt + 1,
                            )
                        },
                        500,
                    )
                }
            }
        } catch (e: SecurityException) {
            result.error("PERMISSION_DENIED", "Missing permission for Wi-Fi Direct.", e.message)
        }
    }

    @SuppressLint("MissingPermission")
    private fun registerLocalDnsSdService(
        mgr: WifiP2pManager,
        channel: WifiP2pManager.Channel,
        deviceName: String,
        httpPort: Int,
        dataPort: Int,
        networkName: String,
        passphrase: String,
        frequency: Int,
    ) {
        val record = linkedMapOf(
            "name" to deviceName.take(40),
            "port" to httpPort.toString(),
            "dport" to dataPort.toString(),
            "ssid" to networkName,
            "psk" to passphrase,
            "freq" to frequency.toString(),
        )
        val serviceInfo = WifiP2pDnsSdServiceInfo.newInstance(
            SERVICE_INSTANCE,
            SERVICE_TYPE,
            record,
        )
        try {
            mgr.addLocalService(
                channel,
                serviceInfo,
                object : WifiP2pManager.ActionListener {
                    override fun onSuccess() {
                        Log.i(TAG, "Registered local P2P DNS-SD service: $networkName ($frequency MHz)")
                    }

                    override fun onFailure(reasonCode: Int) {
                        Log.w(TAG, "addLocalService failed reason=$reasonCode")
                    }
                },
            )
        } catch (e: SecurityException) {
            Log.w(TAG, "addLocalService SecurityException", e)
        }
    }

    @SuppressLint("MissingPermission")
    private fun startPeerDiscovery(result: OnceResult) {
        val mgr = manager
        val channel = ensureChannel()
        if (mgr == null || channel == null) {
            result.error("P2P_UNSUPPORTED", "Wi-Fi Direct is not available on this device.", null)
            return
        }
        val wm = context.getSystemService(Context.WIFI_SERVICE) as? WifiManager
        if (wm != null && !wm.isWifiEnabled) {
            result.error("WIFI_DISABLED", "Wi-Fi is turned off.", null)
            return
        }

        stopPeerDiscoveryInternal()
        discoveredPeers.clear()
        serviceRecords.clear()
        discoveryActive = true

        val receiver = object : BroadcastReceiver() {
            override fun onReceive(ctx: Context?, intent: Intent?) {
                if (!discoveryActive) return
                if (intent?.action == WifiP2pManager.WIFI_P2P_PEERS_CHANGED_ACTION) {
                    requestPeersSnapshot(mgr, channel)
                }
            }
        }
        discoveryReceiver = receiver
        val filter = IntentFilter(WifiP2pManager.WIFI_P2P_PEERS_CHANGED_ACTION)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            context.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
        } else {
            @Suppress("DEPRECATION")
            context.registerReceiver(receiver, filter)
        }

        val txtListener = WifiP2pManager.DnsSdTxtRecordListener { fullDomain, record, device ->
            if (!discoveryActive) return@DnsSdTxtRecordListener
            if (fullDomain.contains(SERVICE_TYPE, ignoreCase = true) || record.containsKey("ssid")) {
                serviceRecords[device.deviceAddress] = HashMap(record)
                discoveredPeers[device.deviceAddress] = device
                emitPeersSnapshot()
            }
        }
        val servListener = WifiP2pManager.DnsSdServiceResponseListener { _, _, device ->
            if (!discoveryActive) return@DnsSdServiceResponseListener
            discoveredPeers[device.deviceAddress] = device
            emitPeersSnapshot()
        }

        try {
            mgr.setDnsSdResponseListeners(channel, servListener, txtListener)
            mgr.clearServiceRequests(
                channel,
                object : WifiP2pManager.ActionListener {
                    override fun onSuccess() {
                        addServiceReqAndDiscover(mgr, channel, result)
                    }

                    override fun onFailure(code: Int) {
                        addServiceReqAndDiscover(mgr, channel, result)
                    }
                },
            )
        } catch (e: SecurityException) {
            stopPeerDiscoveryInternal()
            result.error("PERMISSION_DENIED", "Missing permission for Wi-Fi Direct.", e.message)
        }
    }

    @SuppressLint("MissingPermission")
    private fun addServiceReqAndDiscover(
        mgr: WifiP2pManager,
        channel: WifiP2pManager.Channel,
        result: OnceResult,
    ) {
        if (!discoveryActive) {
            result.success(null)
            return
        }
        try {
            val req = WifiP2pDnsSdServiceRequest.newInstance()
            mgr.addServiceRequest(
                channel,
                req,
                object : WifiP2pManager.ActionListener {
                    override fun onSuccess() {
                        triggerDiscoveryRound(mgr, channel, result)
                    }

                    override fun onFailure(code: Int) {
                        triggerPeerOnlyDiscovery(mgr, channel, result)
                    }
                },
            )
        } catch (e: SecurityException) {
            result.error("PERMISSION_DENIED", "Missing permission for Wi-Fi Direct.", e.message)
        }
    }

    @SuppressLint("MissingPermission")
    private fun triggerDiscoveryRound(
        mgr: WifiP2pManager,
        channel: WifiP2pManager.Channel,
        result: OnceResult?,
    ) {
        if (!discoveryActive) return
        try {
            mgr.discoverServices(
                channel,
                object : WifiP2pManager.ActionListener {
                    override fun onSuccess() {
                        requestPeersSnapshot(mgr, channel)
                        scheduleDiscoveryRefresh(mgr, channel)
                        result?.success(null)
                    }

                    override fun onFailure(code: Int) {
                        Log.w(TAG, "discoverServices failed code=$code, falling back to discoverPeers")
                        triggerPeerOnlyDiscovery(mgr, channel, result)
                    }
                },
            )
        } catch (e: SecurityException) {
            result?.error("PERMISSION_DENIED", "Missing permission for Wi-Fi Direct.", e.message)
        }
    }

    @SuppressLint("MissingPermission")
    private fun triggerPeerOnlyDiscovery(
        mgr: WifiP2pManager,
        channel: WifiP2pManager.Channel,
        result: OnceResult?,
    ) {
        if (!discoveryActive) return
        try {
            mgr.discoverPeers(
                channel,
                object : WifiP2pManager.ActionListener {
                    override fun onSuccess() {
                        requestPeersSnapshot(mgr, channel)
                        scheduleDiscoveryRefresh(mgr, channel)
                        result?.success(null)
                    }

                    override fun onFailure(code: Int) {
                        result?.error(
                            reasonCodeToErrorCode(code),
                            "Could not scan for nearby Wi-Fi Direct networks (${reasonName(code)}).",
                            code,
                        )
                    }
                },
            )
        } catch (e: SecurityException) {
            result?.error("PERMISSION_DENIED", "Missing permission for Wi-Fi Direct.", e.message)
        }
    }

    private fun scheduleDiscoveryRefresh(mgr: WifiP2pManager, channel: WifiP2pManager.Channel) {
        discoveryRefreshRunnable?.let { mainHandler.removeCallbacks(it) }
        val r = Runnable {
            if (!discoveryActive) return@Runnable
            requestPeersSnapshot(mgr, channel)
            triggerDiscoveryRound(mgr, channel, null)
        }
        discoveryRefreshRunnable = r
        mainHandler.postDelayed(r, 4000)
    }

    @SuppressLint("MissingPermission")
    private fun requestPeersSnapshot(mgr: WifiP2pManager, channel: WifiP2pManager.Channel) {
        if (!discoveryActive) return
        try {
            mgr.requestPeers(channel) { peers ->
                if (!discoveryActive) return@requestPeers
                val live = peers?.deviceList?.toList().orEmpty()
                val liveAddrs = live.map { it.deviceAddress }.toSet()
                for (d in live) {
                    discoveredPeers[d.deviceAddress] = d
                }
                discoveredPeers.keys.retainAll { addr ->
                    liveAddrs.contains(addr) || serviceRecords.containsKey(addr)
                }
                emitPeersSnapshot()
            }
        } catch (_: SecurityException) {
        }
    }

    private fun emitPeersSnapshot() {
        val sink = eventSink ?: return
        val items = discoveredPeers.values.map { dev ->
            val rec = serviceRecords[dev.deviceAddress]
            val isFileDrop = rec != null
            val displayName = rec?.get("name")?.takeIf { it.isNotBlank() }
                ?: dev.deviceName?.takeIf { it.isNotBlank() }
                ?: dev.deviceAddress
            val freq = rec?.get("freq")?.toIntOrNull() ?: 0
            mapOf(
                "deviceAddress" to dev.deviceAddress,
                "deviceName" to displayName,
                "isGroupOwner" to (dev.isGroupOwner || isFileDrop),
                "isFileDrop" to isFileDrop,
                "networkName" to rec?.get("ssid"),
                "passphrase" to rec?.get("psk"),
                "httpPort" to (rec?.get("port")?.toIntOrNull() ?: 0),
                "dataPort" to (rec?.get("dport")?.toIntOrNull() ?: 0),
                "frequency" to freq,
                "status" to peerStatusLabel(dev.status),
            )
        }.sortedWith(
            compareByDescending<Map<String, Any?>> { it["isFileDrop"] == true }
                .thenByDescending { it["isGroupOwner"] == true }
                .thenBy { (it["deviceName"] as? String).orEmpty().lowercase() },
        )
        mainHandler.post { sink.success(items) }
    }

    @SuppressLint("MissingPermission")
    private fun stopPeerDiscoveryInternal() {
        discoveryActive = false
        discoveryRefreshRunnable?.let { mainHandler.removeCallbacks(it) }
        discoveryRefreshRunnable = null
        discoveryReceiver?.let {
            try {
                context.unregisterReceiver(it)
            } catch (_: Exception) {
            }
        }
        discoveryReceiver = null
        val mgr = manager ?: return
        val ch = p2pChannel ?: return
        try {
            mgr.stopPeerDiscovery(ch, null)
            mgr.clearServiceRequests(ch, null)
        } catch (_: SecurityException) {
        }
    }

    @SuppressLint("MissingPermission")
    private fun connectToPeer(
        deviceAddress: String,
        networkName: String?,
        passphrase: String?,
        result: OnceResult,
    ) {
        val mgr = manager
        val channel = ensureChannel()
        if (mgr == null || channel == null) {
            result.error("P2P_UNSUPPORTED", "Wi-Fi Direct is not available on this device.", null)
            return
        }
        if (deviceAddress.isBlank() && (networkName.isNullOrBlank() || passphrase.isNullOrBlank())) {
            result.error("INVALID_ARGS", "No peer address or network selected.", null)
            return
        }

        stopPeerDiscoveryInternal()

        val useFastJoin = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q &&
            !networkName.isNullOrBlank() &&
            !passphrase.isNullOrBlank()

        val connectLegacy = {
            if (deviceAddress.isBlank()) {
                result.error("ERROR", "Could not connect to the selected network.", null)
            } else {
                val legacyConfig = WifiP2pConfig().apply {
                    this.deviceAddress = deviceAddress
                    wps.setup = WpsInfo.PBC
                    groupOwnerIntent = 0
                }
                try {
                    mgr.connect(
                        channel,
                        legacyConfig,
                        object : WifiP2pManager.ActionListener {
                            override fun onSuccess() {
                                waitForConnectionInfo(mgr, channel, result, 0)
                            }

                            override fun onFailure(code: Int) {
                                result.error(
                                    reasonCodeToErrorCode(code),
                                    "Could not connect to the selected device (${reasonName(code)}).",
                                    code,
                                )
                            }
                        },
                    )
                } catch (e: SecurityException) {
                    result.error("PERMISSION_DENIED", "Missing permission for Wi-Fi Direct.", e.message)
                }
            }
        }

        if (useFastJoin && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val fastConfig = WifiP2pConfig.Builder()
                .setNetworkName(networkName!!)
                .setPassphrase(passphrase!!)
                .enablePersistentMode(false)
                .build()
            try {
                mgr.connect(
                    channel,
                    fastConfig,
                    object : WifiP2pManager.ActionListener {
                        override fun onSuccess() {
                            Log.i(TAG, "Fast direct join to $networkName initiated")
                            waitForConnectionInfo(mgr, channel, result, 0)
                        }

                        override fun onFailure(code: Int) {
                            Log.w(TAG, "Fast direct join failed code=$code; falling back to WPS PBC")
                            connectLegacy()
                        }
                    },
                )
            } catch (e: SecurityException) {
                result.error("PERMISSION_DENIED", "Missing permission for Wi-Fi Direct.", e.message)
            }
        } else {
            connectLegacy()
        }
    }

    @SuppressLint("MissingPermission")
    private fun waitForConnectionInfo(
        mgr: WifiP2pManager,
        channel: WifiP2pManager.Channel,
        result: OnceResult,
        attempt: Int,
    ) {
        if (result.isDone()) return
        try {
            mgr.requestConnectionInfo(channel) { info ->
                val address = info?.groupOwnerAddress?.hostAddress
                if (info != null && info.groupFormed && !address.isNullOrEmpty()) {
                    mgr.requestGroupInfo(channel) { group ->
                        val freq = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                            group?.frequency ?: 0
                        } else {
                            0
                        }
                        result.success(
                            mapOf(
                                "groupOwnerAddress" to address,
                                "isGroupOwner" to info.isGroupOwner,
                                "frequency" to freq,
                                "is5Ghz" to (freq >= 5000),
                            ),
                        )
                    }
                } else if (attempt >= 50) {
                    result.error(
                        "NO_GROUP_INFO",
                        "Connection timed out. Make sure the other device is in Receive mode and accepts.",
                        null,
                    )
                } else {
                    mainHandler.postDelayed(
                        { waitForConnectionInfo(mgr, channel, result, attempt + 1) },
                        500,
                    )
                }
            }
        } catch (e: SecurityException) {
            result.error("PERMISSION_DENIED", "Missing permission for Wi-Fi Direct.", e.message)
        }
    }

    @SuppressLint("MissingPermission")
    private fun removeGroup(result: OnceResult) {
        stopPeerDiscoveryInternal()
        val mgr = manager
        val channel = p2pChannel
        if (mgr == null || channel == null) {
            result.success(null)
            return
        }
        try {
            mgr.clearLocalServices(channel, null)
            mgr.cancelConnect(channel, null)
            mgr.removeGroup(
                channel,
                object : WifiP2pManager.ActionListener {
                    override fun onSuccess() {
                        result.success(null)
                    }

                    override fun onFailure(reasonCode: Int) {
                        result.success(null)
                    }
                },
            )
        } catch (_: SecurityException) {
            result.success(null)
        }
    }

    private fun acquireTransferLock() {
        try {
            val wm = context.getSystemService(Context.WIFI_SERVICE) as? WifiManager
            if (wm != null && (wifiLock == null || wifiLock?.isHeld == false)) {
                val mode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    WifiManager.WIFI_MODE_FULL_LOW_LATENCY
                } else {
                    @Suppress("DEPRECATION")
                    WifiManager.WIFI_MODE_FULL_HIGH_PERF
                }
                wifiLock = wm.createWifiLock(mode, "FileDrop:TransferWifiLock").apply {
                    setReferenceCounted(false)
                    acquire()
                }
            }
        } catch (e: Exception) {
            Log.w(TAG, "Could not acquire WifiLock", e)
        }

        try {
            val pm = context.getSystemService(Context.POWER_SERVICE) as? PowerManager
            if (pm != null && (wakeLock == null || wakeLock?.isHeld == false)) {
                wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "FileDrop:TransferWakeLock").apply {
                    setReferenceCounted(false)
                    acquire(30L * 60L * 1000L)
                }
            }
        } catch (e: Exception) {
            Log.w(TAG, "Could not acquire WakeLock", e)
        }
    }

    private fun releaseTransferLock() {
        try {
            if (wifiLock?.isHeld == true) wifiLock?.release()
        } catch (_: Exception) {
        }
        try {
            if (wakeLock?.isHeld == true) wakeLock?.release()
        } catch (_: Exception) {
        }
    }

    private fun exportToDownloads(sourcePath: String, fileName: String, result: OnceResult) {
        ioExecutor.execute {
            try {
                val src = File(sourcePath)
                if (!src.exists()) {
                    result.error("NOT_FOUND", "Source file not found.", null)
                    return@execute
                }
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    val values = ContentValues().apply {
                        put(MediaStore.Downloads.DISPLAY_NAME, fileName)
                        put(MediaStore.Downloads.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/FileDrop")
                        put(MediaStore.Downloads.IS_PENDING, 1)
                    }
                    val resolver = context.contentResolver
                    val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
                    if (uri == null) {
                        result.error("EXPORT_FAILED", "Could not create entry in Downloads.", null)
                        return@execute
                    }
                    try {
                        resolver.openOutputStream(uri)?.use { out ->
                            FileInputStream(src).use { input ->
                                FileUtils.copy(input, out)
                            }
                        }
                        val done = ContentValues().apply {
                            put(MediaStore.Downloads.IS_PENDING, 0)
                        }
                        resolver.update(uri, done, null, null)
                        result.success("Downloads/FileDrop/$fileName")
                    } catch (e: Exception) {
                        resolver.delete(uri, null, null)
                        result.error("EXPORT_FAILED", e.message, null)
                    }
                } else {
                    @Suppress("DEPRECATION")
                    val dir = File(
                        Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS),
                        "FileDrop",
                    )
                    dir.mkdirs()
                    val dest = File(dir, fileName)
                    src.copyTo(dest, overwrite = true)
                    result.success(dest.absolutePath)
                }
            } catch (e: Exception) {
                result.error("EXPORT_FAILED", e.message, null)
            }
        }
    }

    fun dispose() {
        stopPeerDiscoveryInternal()
        releaseTransferLock()
        ioExecutor.shutdownNow()
    }

    private fun buildDirectSsid(deviceName: String): String {
        val cleaned = deviceName.replace(Regex("[^A-Za-z0-9_-]"), "").take(18)
        val suffix = if (cleaned.isEmpty()) "Device" else cleaned
        return "DIRECT-FD-$suffix"
    }

    private fun generatePassphrase(length: Int): String {
        val rnd = SecureRandom()
        return buildString(length) {
            repeat(length) {
                append(PASS_CHARS[rnd.nextInt(PASS_CHARS.length)])
            }
        }
    }

    private fun peerStatusLabel(status: Int): String = when (status) {
        WifiP2pDevice.AVAILABLE -> "available"
        WifiP2pDevice.INVITED -> "invited"
        WifiP2pDevice.CONNECTED -> "connected"
        WifiP2pDevice.FAILED -> "failed"
        WifiP2pDevice.UNAVAILABLE -> "unavailable"
        else -> "unknown"
    }

    private fun reasonCodeToErrorCode(reasonCode: Int): String = when (reasonCode) {
        WifiP2pManager.P2P_UNSUPPORTED -> "P2P_UNSUPPORTED"
        WifiP2pManager.BUSY -> "BUSY"
        else -> "ERROR"
    }

    private fun reasonName(reasonCode: Int): String = when (reasonCode) {
        WifiP2pManager.P2P_UNSUPPORTED -> "P2P_UNSUPPORTED"
        WifiP2pManager.BUSY -> "BUSY"
        WifiP2pManager.ERROR -> "ERROR"
        else -> "reason=$reasonCode"
    }

    private class OnceResult(
        private val delegate: MethodChannel.Result,
        private val handler: Handler,
    ) {
        private val done = AtomicBoolean(false)

        fun isDone(): Boolean = done.get()

        fun success(value: Any?) {
            if (done.compareAndSet(false, true)) {
                handler.post { delegate.success(value) }
            }
        }

        fun error(code: String, message: String?, details: Any?) {
            if (done.compareAndSet(false, true)) {
                handler.post { delegate.error(code, message, details) }
            }
        }
    }
}

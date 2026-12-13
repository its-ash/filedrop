package com.itsash.filedrop

import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.EventChannel
import io.flutter.plugin.common.MethodChannel

class MainActivity : FlutterActivity() {
    private var wifiDirectHandler: WifiDirectHandler? = null

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        val handler = WifiDirectHandler(applicationContext)
        wifiDirectHandler = handler

        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, WifiDirectHandler.CHANNEL_NAME)
            .setMethodCallHandler(handler)
        EventChannel(flutterEngine.dartExecutor.binaryMessenger, WifiDirectHandler.EVENTS_CHANNEL_NAME)
            .setStreamHandler(handler)
    }

    override fun onDestroy() {
        wifiDirectHandler?.dispose()
        wifiDirectHandler = null
        super.onDestroy()
    }
}

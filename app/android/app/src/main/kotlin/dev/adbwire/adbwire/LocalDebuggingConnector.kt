package dev.adbwire.adbwire

import android.content.Context
import android.net.ConnectivityManager
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.util.Log
import java.io.File
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Proxy
import java.net.Socket
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/** Revalidates a fresh local adbd endpoint through NSD for every stream. */
internal class LocalDebuggingConnector(private val context: Context) : LocalAdbConnector {
    private val nsd = context.getSystemService(Context.NSD_SERVICE) as NsdManager
    private val connectivity = context.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
    private val main = Handler(Looper.getMainLooper())

    private fun transferFd(socket: Socket): Int {
        return try {
            val descriptor = ParcelFileDescriptor.fromSocket(socket)
            socket.close()
            val fd = descriptor.detachFd()
            descriptor.close()
            fd
        } catch (_: Exception) {
            runCatching { socket.close() }
            -1
        }
    }

    override fun openRelaySocket(host: String, port: Int): Int {
        if (host.isEmpty() || host.length > 253 || port !in 1..65535) return -1
        val network = DeviceNetworks.relayNetwork(connectivity)
        val socket = Socket(Proxy.NO_PROXY)
        return try {
            socket.tcpNoDelay = true
            val timeout = 4000
            if (network != null) {
                network.bindSocket(socket)
                val address = network.getAllByName(host).firstOrNull()
                if (address == null) {
                    runCatching { socket.close() }
                    return -1
                }
                socket.connect(InetSocketAddress(address, port), timeout)
            } else {
                socket.connect(InetSocketAddress(host, port), timeout)
            }
            transferFd(socket)
        } catch (error: Exception) {
            Log.w("AdbwireAgent", "relay socket: " + error.javaClass.simpleName)
            runCatching { socket.close() }
            -1
        }
    }

    private fun loopbackPort(): Int? {
        val file = File(context.filesDir, "local-adbd-port")
        if (!file.isFile) return null
        val text = runCatching { file.readText().trim() }.getOrNull()
        val port = text?.toIntOrNull()
        return port?.takeIf { it in 1..65535 }
    }

    private fun connectLoopback(port: Int): Int {
        val socket = Socket(Proxy.NO_PROXY)
        return try {
            socket.tcpNoDelay = true
            socket.connect(InetSocketAddress(InetAddress.getLoopbackAddress(), port), 600)
            val descriptor = ParcelFileDescriptor.fromSocket(socket)
            socket.close()
            val fd = descriptor.detachFd()
            descriptor.close()
            fd
        } catch (_: Exception) {
            runCatching { socket.close() }
            -1
        }
    }

    override fun openLocalAdb(): Int {
        val port = loopbackPort()
        if (port != null) {
            val local = connectLoopback(port)
            if (local >= 0) return local
        }
        val probe = Probe()
        probe.start()
        val result = try {
            probe.queue.poll(4500, TimeUnit.MILLISECONDS)
        } catch (_: InterruptedException) {
            null
        }
        val endpoint = result?.endpoint
        if (endpoint == null) {
            probe.finish(null)
            return -1
        }
        val socket = endpoint.connectFreshSocket(connectivity) ?: return -1
        return transferFd(socket)
    }

    private data class EndpointResult(val endpoint: DebugEndpoint?)

    private inner class Probe {
        val queue = LinkedBlockingQueue<EndpointResult>()
        private val finished = AtomicBoolean(false)
        private val timeout = Runnable { finish(null) }

        private val listener = object : NsdManager.DiscoveryListener {
            override fun onServiceFound(info: NsdServiceInfo) {
                try {
                    val resolver = object : NsdManager.ResolveListener {
                        override fun onServiceResolved(resolved: NsdServiceInfo) {
                            try {
                                val address = resolved.host ?: return
                                val endpoint = DebugEndpoint(
                                    address, resolved.port, resolved.serviceName, 0
                                )
                                if (endpoint.isLocal()) finish(endpoint)
                            } catch (error: Exception) {
                                Log.w("AdbwireAgent", "nsd resolve callback: " + error.javaClass.simpleName)
                            }
                        }

                        override fun onResolveFailed(info: NsdServiceInfo, code: Int) = Unit
                    }
                    nsd.resolveService(info, resolver)
                } catch (error: Exception) {
                    Log.w("AdbwireAgent", "nsd resolve: " + error.javaClass.simpleName)
                }
            }

            override fun onStartDiscoveryFailed(type: String, code: Int) = finish(null)
            override fun onStopDiscoveryFailed(type: String, code: Int) = Unit
            override fun onDiscoveryStarted(type: String) = Unit
            override fun onDiscoveryStopped(type: String) = Unit
            override fun onServiceLost(info: NsdServiceInfo) = Unit
        }

        fun start() {
            main.post {
                try {
                    nsd.discoverServices("_adb-tls-connect._tcp.", NsdManager.PROTOCOL_DNS_SD, listener)
                } catch (error: RuntimeException) {
                    Log.w("AdbwireAgent", "nsd discovery: " + error.javaClass.simpleName)
                    finish(null)
                }
            }
            main.postDelayed(timeout, 4000)
        }

        fun finish(endpoint: DebugEndpoint?) {
            if (!finished.compareAndSet(false, true)) return
            queue.offer(EndpointResult(endpoint))
            main.post {
                main.removeCallbacks(timeout)
                runCatching { nsd.stopServiceDiscovery(listener) }
            }
        }
    }
}

package dev.adbwire.adbwire

import android.os.SystemClock
import java.io.IOException
import java.net.ConnectException
import java.net.Inet6Address
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.NetworkInterface
import java.net.Socket
import java.net.SocketTimeoutException

/** Foreground-only candidate, never serialized, persisted or logged. */
internal class DebugEndpoint(
    private val address: InetAddress,
    private val port: Int,
    private val service: String,
    val generation: Long
) {
    val seenAt = SystemClock.elapsedRealtime()
    private val scope = (address as? Inet6Address)?.scopeId ?: 0

    fun sameEndpoint(other: DebugEndpoint): Boolean =
        address == other.address && scope == other.scope && port == other.port &&
            service == other.service && generation == other.generation

    fun isLocal(): Boolean {
        return try {
            val iface = NetworkInterface.getByInetAddress(address) ?: return false
            iface.isUp && iface.inetAddresses.asSequence().any { local ->
                NativeCore.matchesLocal(address.address, scope, port, local.address, iface.index)
            }
        } catch (_: Exception) {
            false
        }
    }

    /** Connect a fresh owned socket after revalidating the local interface. */
    fun connectFreshSocket(): Socket? {
        val socket = Socket()
        return try {
            if (!isLocal()) {
                socket.close()
                return null
            }
            socket.bind(InetSocketAddress(address, 0))
            socket.tcpNoDelay = true
            if (!isLocal()) {
                socket.close()
                return null
            }
            socket.connect(InetSocketAddress(address, port), 1500)
            if (!isLocal()) {
                socket.close()
                return null
            }
            socket
        } catch (_: IOException) {
            runCatching { socket.close() }
            null
        } catch (_: SecurityException) {
            runCatching { socket.close() }
            null
        }
    }

    // No DNS, proxy, retry, reads, writes, TLS or ADB protocol operations.
    fun connectOnce(socket: Socket, startedAt: Long): TcpResult = try {
        socket.use {
            if (!isLocal()) return TcpResult.STALE
            it.bind(InetSocketAddress(address, 0))
            if (!isLocal() || SystemClock.elapsedRealtime() - startedAt !in 0L..7000L) {
                return TcpResult.STALE
            }
            it.connect(InetSocketAddress(address, port), 1500)
            TcpResult.CONNECTED
        }
    } catch (_: SocketTimeoutException) {
        TcpResult.TIMEOUT
    } catch (_: ConnectException) {
        TcpResult.REFUSED
    } catch (_: SecurityException) {
        TcpResult.DENIED
    } catch (_: IOException) {
        TcpResult.FAILED
    }
}

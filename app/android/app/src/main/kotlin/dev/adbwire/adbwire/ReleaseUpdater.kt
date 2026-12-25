package dev.adbwire.adbwire

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.StatFs
import android.util.Log
import dev.adbwire.adbwire.Models.*
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.Locale
import java.util.concurrent.atomic.AtomicBoolean

private class ChecksumMismatch : IOException()

/**
 * Downloads a GitHub Release APK, verifies it against SHA256SUMS and the
 * installed package identity, then hands it to Android's system installer.
 * Nothing is installed silently; Android always shows its own confirmation.
 */
internal class ReleaseUpdater(private val context: Context) {
    companion object {
        private const val REPO = "revesis/adbwire"
        private const val MAX_APK_BYTES = 256L * 1024 * 1024
        private const val MAX_CHECKSUM_BYTES = 64 * 1024
        private const val BUFFER_BYTES = 64 * 1024
        private const val CONNECT_TIMEOUT_MS = 15_000
        private const val READ_TIMEOUT_MS = 30_000
        private const val UPDATE_ACTION = "dev.adbwire.adbwire.INSTALL_STATUS"
        private val TAG_PATTERN = Regex("^[A-Za-z0-9._-]{1,64}$")
        private val ASSET_PATTERN = Regex("^adbwire-android-arm64(?:-debug)?\\.apk$")
        private val SHA256_PATTERN = Regex("^[0-9a-fA-F]{64}$")
        private val CHECKSUM_LINE = Regex("^([0-9a-fA-F]{64})\\s+\\*?(.+)$")
    }

    private val busy = AtomicBoolean(false)

    fun install(
        tag: String,
        assetName: String,
        expectedSha256: String,
        expectedSize: Long,
        onProgress: (Long, Long) -> Unit,
    ): UpdateInstallResult {
        if (!busy.compareAndSet(false, true)) return UpdateInstallResult.INSTALL_FAILED
        try {
            if (!context.packageManager.canRequestPackageInstalls()) {
                return UpdateInstallResult.PERMISSION_REQUIRED
            }
            if (!TAG_PATTERN.matches(tag) ||
                !ASSET_PATTERN.matches(assetName) ||
                !SHA256_PATTERN.matches(expectedSha256) ||
                expectedSize <= 0 ||
                expectedSize > MAX_APK_BYTES
            ) {
                return UpdateInstallResult.INSTALL_FAILED
            }
            val expectedSha = expectedSha256.lowercase(Locale.US)
            val usable = try {
                StatFs(context.cacheDir.absolutePath).availableBytes
            } catch (_: Exception) {
                0L
            }
            if (usable < expectedSize * 2 + 16L * 1024 * 1024) {
                return UpdateInstallResult.INSUFFICIENT_STORAGE
            }
            val dir = File(context.cacheDir, "updates")
            if (!dir.isDirectory && !dir.mkdirs()) return UpdateInstallResult.INSTALL_FAILED
            dir.listFiles()?.forEach { it.delete() }

            val base = "https://github.com/$REPO/releases/download/${Uri.encode(tag)}"
            val checksum = try {
                fetchChecksum("$base/SHA256SUMS", assetName)
            } catch (_: Exception) {
                return UpdateInstallResult.CHECKSUM_FAILED
            }
            if (checksum == null || checksum != expectedSha) {
                return UpdateInstallResult.CHECKSUM_FAILED
            }

            val part = File(dir, "update.apk.part")
            val apk = File(dir, "update.apk")
            try {
                download("$base/${Uri.encode(assetName)}", part, expectedSize, expectedSha, onProgress)
            } catch (_: ChecksumMismatch) {
                part.delete()
                return UpdateInstallResult.CHECKSUM_FAILED
            } catch (_: Exception) {
                part.delete()
                return UpdateInstallResult.DOWNLOAD_FAILED
            }
            if (!part.renameTo(apk)) {
                part.delete()
                return UpdateInstallResult.INSTALL_FAILED
            }
            val verification = verifyPackage(apk)
            if (verification != null) {
                apk.delete()
                return verification
            }
            val started = commit(apk)
            apk.delete()
            return if (started) UpdateInstallResult.STARTED else UpdateInstallResult.INSTALL_FAILED
        } finally {
            busy.set(false)
        }
    }

    private fun fetchChecksum(url: String, assetName: String): String? {
        val connection = open(url)
        try {
            val text = readBounded(connection, MAX_CHECKSUM_BYTES)
            var found: String? = null
            for (raw in text.lineSequence()) {
                val match = CHECKSUM_LINE.matchEntire(raw.trim()) ?: continue
                if (match.groupValues[2].trim() != assetName) continue
                val hash = match.groupValues[1].lowercase(Locale.US)
                if (found != null && found != hash) return null
                found = hash
            }
            return found
        } finally {
            connection.disconnect()
        }
    }

    private fun readBounded(connection: HttpURLConnection, limit: Int): String {
        connection.inputStream.use { input ->
            val output = ByteArrayOutputStream()
            val buffer = ByteArray(4096)
            var total = 0
            while (true) {
                val read = input.read(buffer)
                if (read < 0) break
                total += read
                if (total > limit) throw IOException("oversized response")
                output.write(buffer, 0, read)
            }
            return output.toString(Charsets.UTF_8.name())
        }
    }

    private fun download(
        url: String,
        file: File,
        expectedSize: Long,
        expectedSha: String,
        onProgress: (Long, Long) -> Unit,
    ) {
        val connection = open(url)
        try {
            val digest = MessageDigest.getInstance("SHA-256")
            val minStep = maxOf(expectedSize / 100, 256L * 1024)
            var total = 0L
            var reported = 0L
            connection.inputStream.use { input ->
                FileOutputStream(file).use { output ->
                    val buffer = ByteArray(BUFFER_BYTES)
                    while (true) {
                        val read = input.read(buffer)
                        if (read < 0) break
                        if (read == 0) continue
                        total += read
                        if (total > expectedSize) throw IOException("asset too large")
                        output.write(buffer, 0, read)
                        digest.update(buffer, 0, read)
                        if (total - reported >= minStep || total == expectedSize) {
                            reported = total
                            onProgress(total, expectedSize)
                        }
                    }
                    output.fd.sync()
                }
            }
            if (total != expectedSize) throw IOException("asset size mismatch")
            val actual = hex(digest.digest())
            if (!MessageDigest.isEqual(actual.toByteArray(), expectedSha.toByteArray())) {
                throw ChecksumMismatch()
            }
            onProgress(total, expectedSize)
        } finally {
            connection.disconnect()
        }
    }

    private fun open(url: String): HttpURLConnection {
        var current = Uri.parse(url)
        repeat(6) {
            if (current.scheme != "https" || !allowedHost(current.host)) {
                throw IOException("blocked update host")
            }
            val connection = URL(current.toString()).openConnection() as HttpURLConnection
            connection.instanceFollowRedirects = false
            connection.connectTimeout = CONNECT_TIMEOUT_MS
            connection.readTimeout = READ_TIMEOUT_MS
            connection.requestMethod = "GET"
            connection.setRequestProperty("User-Agent", "adbwire-updater")
            val code = connection.responseCode
            if (code in 300..399) {
                val location = connection.getHeaderField("Location")
                connection.disconnect()
                if (location.isNullOrBlank()) throw IOException("missing redirect")
                current = Uri.parse(location)
                return@repeat
            }
            if (code != 200) {
                connection.disconnect()
                throw IOException("http $code")
            }
            return connection
        }
        throw IOException("too many redirects")
    }

    private fun allowedHost(host: String?): Boolean =
        host == "github.com" ||
            host == "api.github.com" ||
            (host != null && host.endsWith(".githubusercontent.com"))

    private fun verifyPackage(apk: File): UpdateInstallResult? {
        val manager = context.packageManager
        val installed = try {
            manager.getPackageInfo(context.packageName, PackageManager.GET_SIGNING_CERTIFICATES)
        } catch (_: Exception) {
            return UpdateInstallResult.PACKAGE_INVALID
        }
        val archive = try {
            manager.getPackageArchiveInfo(apk.absolutePath, PackageManager.GET_SIGNING_CERTIFICATES)
        } catch (_: Exception) {
            null
        } ?: return UpdateInstallResult.PACKAGE_INVALID
        if (archive.packageName != context.packageName) {
            return UpdateInstallResult.PACKAGE_INVALID
        }
        if (archive.longVersionCode <= installed.longVersionCode) {
            return UpdateInstallResult.VERSION_NOT_NEWER
        }
        val currentSigners = installed.signingInfo?.apkContentsSigners
        val nextSigners = archive.signingInfo?.apkContentsSigners
        if (currentSigners != null && nextSigners != null) {
            val current = currentSigners.map { hex(MessageDigest.getInstance("SHA-256").digest(it.toByteArray())) }.toSet()
            val next = nextSigners.map { hex(MessageDigest.getInstance("SHA-256").digest(it.toByteArray())) }.toSet()
            if (current.isEmpty() || next.isEmpty() || current != next) {
                return UpdateInstallResult.SIGNATURE_MISMATCH
            }
        }
        return null
    }

    private fun commit(apk: File): Boolean {
        val installer = context.packageManager.packageInstaller
        var sessionId = -1
        try {
            val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
            params.setSize(apk.length())
            sessionId = installer.createSession(params)
            val session = installer.openSession(sessionId)
            try {
                apk.inputStream().use { input ->
                    session.openWrite("base.apk", 0, apk.length()).use { output ->
                        input.copyTo(output, BUFFER_BYTES)
                        session.fsync(output)
                    }
                }
                val intent = Intent(context, InstallResultReceiver::class.java).setAction(UPDATE_ACTION)
                val flags = PendingIntent.FLAG_UPDATE_CURRENT or
                    (if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0)
                val pending = PendingIntent.getBroadcast(context, sessionId, intent, flags)
                session.commit(pending.intentSender)
            } finally {
                session.close()
            }
            return true
        } catch (_: Exception) {
            if (sessionId >= 0) runCatching { installer.abandonSession(sessionId) }
            return false
        }
    }

    private fun hex(bytes: ByteArray): String {
        val output = StringBuilder(bytes.size * 2)
        for (byte in bytes) output.append(String.format(Locale.US, "%02x", byte.toInt() and 0xff))
        return output.toString()
    }
}

class InstallResultReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                val confirm = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableExtra(Intent.EXTRA_INTENT)
                }
                if (confirm == null) {
                    Log.w("AdbwireUpdate", "installer confirmation intent missing")
                } else {
                    confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    runCatching { context.startActivity(confirm) }
                        .onFailure { Log.w("AdbwireUpdate", "could not open installer confirmation") }
                }
            }
            PackageInstaller.STATUS_SUCCESS -> Log.i("AdbwireUpdate", "install session completed")
            else -> Log.w("AdbwireUpdate", "install session failed")
        }
    }
}

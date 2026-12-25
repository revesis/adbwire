package dev.adbwire.adbwire;

import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.content.pm.SigningInfo;
import android.net.Uri;
import android.os.Build;
import android.os.StatFs;
import dev.adbwire.adbwire.Models.*;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.HashSet;
import java.util.Locale;
import java.util.Set;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Downloads a GitHub Release APK, verifies it against SHA256SUMS and the
 * installed package identity, then hands it to Android's system installer.
 * Nothing is installed silently; Android always shows its own confirmation.
 */
final class ReleaseUpdater {
    private static final String REPO = "revesis/adbwire";
    private static final long MAX_APK_BYTES = 256L * 1024 * 1024;
    private static final int MAX_CHECKSUM_BYTES = 64 * 1024;
    private static final int BUFFER_BYTES = 64 * 1024;
    private static final int CONNECT_TIMEOUT_MS = 15_000;
    private static final int READ_TIMEOUT_MS = 30_000;
    private static final String UPDATE_ACTION = "dev.adbwire.adbwire.INSTALL_STATUS";
    private static final Pattern TAG_PATTERN = Pattern.compile("[A-Za-z0-9._-]{1,64}");
    private static final Pattern ASSET_PATTERN = Pattern.compile("adbwire-android-arm64(?:-debug)?\\.apk");
    private static final Pattern SHA256_PATTERN = Pattern.compile("[0-9a-fA-F]{64}");
    private static final Pattern CHECKSUM_LINE = Pattern.compile("([0-9a-fA-F]{64})\\s+\\*?(.+)");

    private static final class ChecksumMismatch extends IOException {}

    private final Context context;
    private final AtomicBoolean busy = new AtomicBoolean();

    ReleaseUpdater(Context context) {
        this.context = context;
    }

    UpdateInstallResult install(String tag, String assetName, String expectedSha256, long expectedSize,
            Backend.Progress progress) {
        if (!busy.compareAndSet(false, true)) return UpdateInstallResult.INSTALL_FAILED;
        try {
            if (!context.getPackageManager().canRequestPackageInstalls()) {
                return UpdateInstallResult.PERMISSION_REQUIRED;
            }
            if (!TAG_PATTERN.matcher(tag).matches() || !ASSET_PATTERN.matcher(assetName).matches()
                    || !SHA256_PATTERN.matcher(expectedSha256).matches()
                    || expectedSize <= 0 || expectedSize > MAX_APK_BYTES) {
                return UpdateInstallResult.INSTALL_FAILED;
            }
            if (availableBytes() < expectedSize * 2 + 16L * 1024 * 1024) {
                return UpdateInstallResult.INSUFFICIENT_STORAGE;
            }
            File directory = new File(context.getCacheDir(), "updates");
            if (!directory.isDirectory() && !directory.mkdirs()) return UpdateInstallResult.INSTALL_FAILED;
            File[] old = directory.listFiles();
            if (old != null) for (File file : old) file.delete();

            String expectedSha = expectedSha256.toLowerCase(Locale.US);
            String base = "https://github.com/" + REPO + "/releases/download/" + Uri.encode(tag);
            try {
                if (!expectedSha.equals(findChecksum(fetchText(base + "/SHA256SUMS"), assetName))) {
                    return UpdateInstallResult.CHECKSUM_FAILED;
                }
            } catch (Exception error) {
                return UpdateInstallResult.CHECKSUM_FAILED;
            }

            File part = new File(directory, "update.apk.part");
            File apk = new File(directory, "update.apk");
            try {
                download(base + "/" + Uri.encode(assetName), part, expectedSize, expectedSha, progress);
            } catch (ChecksumMismatch error) {
                part.delete();
                return UpdateInstallResult.CHECKSUM_FAILED;
            } catch (Exception error) {
                part.delete();
                return UpdateInstallResult.DOWNLOAD_FAILED;
            }
            if (!part.renameTo(apk)) {
                part.delete();
                return UpdateInstallResult.INSTALL_FAILED;
            }
            try {
                UpdateInstallResult rejected = verifyPackage(apk);
                if (rejected != null) return rejected;
                return commit(apk) ? UpdateInstallResult.STARTED : UpdateInstallResult.INSTALL_FAILED;
            } finally {
                apk.delete();
            }
        } finally {
            busy.set(false);
        }
    }

    private long availableBytes() {
        try {
            return new StatFs(context.getCacheDir().getAbsolutePath()).getAvailableBytes();
        } catch (RuntimeException error) {
            return 0;
        }
    }

    /** The hash listed for the asset, or null when it is missing or listed with different hashes. */
    static String findChecksum(String text, String assetName) {
        String found = null;
        for (String line : text.split("\\R")) {
            Matcher match = CHECKSUM_LINE.matcher(line.trim());
            if (!match.matches() || !match.group(2).trim().equals(assetName)) continue;
            String hash = match.group(1).toLowerCase(Locale.US);
            if (found != null && !found.equals(hash)) return null;
            found = hash;
        }
        return found;
    }

    private static String fetchText(String url) throws IOException {
        HttpURLConnection connection = open(url);
        try (InputStream input = connection.getInputStream()) {
            ByteArrayOutputStream output = new ByteArrayOutputStream();
            byte[] buffer = new byte[4096];
            int read;
            while ((read = input.read(buffer)) >= 0) {
                if (output.size() + read > MAX_CHECKSUM_BYTES) throw new IOException("oversized response");
                output.write(buffer, 0, read);
            }
            return new String(output.toByteArray(), StandardCharsets.UTF_8);
        } finally {
            connection.disconnect();
        }
    }

    private static MessageDigest sha256() {
        try {
            return MessageDigest.getInstance("SHA-256");
        } catch (NoSuchAlgorithmException error) {
            throw new IllegalStateException(error);
        }
    }

    private static void download(String url, File file, long expectedSize, String expectedSha,
            Backend.Progress progress) throws IOException {
        HttpURLConnection connection = open(url);
        try {
            MessageDigest digest = sha256();
            long step = Math.max(expectedSize / 100, 256L * 1024);
            long total = 0;
            long reported = 0;
            try (InputStream input = connection.getInputStream();
                    FileOutputStream output = new FileOutputStream(file)) {
                byte[] buffer = new byte[BUFFER_BYTES];
                int read;
                while ((read = input.read(buffer)) >= 0) {
                    if (read == 0) continue;
                    total += read;
                    if (total > expectedSize) throw new IOException("asset too large");
                    output.write(buffer, 0, read);
                    digest.update(buffer, 0, read);
                    if (total - reported >= step || total == expectedSize) {
                        reported = total;
                        progress.update(total, expectedSize);
                    }
                }
                output.getFD().sync();
            }
            if (total != expectedSize) throw new IOException("asset size mismatch");
            if (!hex(digest.digest()).equals(expectedSha)) throw new ChecksumMismatch();
        } finally {
            connection.disconnect();
        }
    }

    /** Follows at most five redirects and checks every host before connecting to it. */
    private static HttpURLConnection open(String url) throws IOException {
        Uri current = Uri.parse(url);
        for (int attempt = 0; attempt < 6; attempt++) {
            if (!"https".equals(current.getScheme()) || !allowedHost(current.getHost())) {
                throw new IOException("blocked update host");
            }
            HttpURLConnection connection = (HttpURLConnection) new URL(current.toString()).openConnection();
            connection.setInstanceFollowRedirects(false);
            connection.setConnectTimeout(CONNECT_TIMEOUT_MS);
            connection.setReadTimeout(READ_TIMEOUT_MS);
            connection.setRequestMethod("GET");
            connection.setRequestProperty("User-Agent", "adbwire-updater");
            int code = connection.getResponseCode();
            if (code == 200) return connection;
            String location = connection.getHeaderField("Location");
            connection.disconnect();
            if (code < 300 || code > 399) throw new IOException("http " + code);
            if (location == null || location.trim().isEmpty()) throw new IOException("missing redirect");
            current = Uri.parse(location);
        }
        throw new IOException("too many redirects");
    }

    static boolean allowedHost(String host) {
        return host != null && (host.equals("github.com") || host.equals("api.github.com")
                || host.endsWith(".githubusercontent.com"));
    }

    /** Null when the package may be handed to the installer. */
    private UpdateInstallResult verifyPackage(File apk) {
        PackageManager manager = context.getPackageManager();
        PackageInfo installed;
        PackageInfo archive;
        try {
            installed = manager.getPackageInfo(
                    context.getPackageName(), PackageManager.GET_SIGNING_CERTIFICATES);
            archive = manager.getPackageArchiveInfo(
                    apk.getAbsolutePath(), PackageManager.GET_SIGNING_CERTIFICATES);
        } catch (Exception error) {
            return UpdateInstallResult.PACKAGE_INVALID;
        }
        if (archive == null || !context.getPackageName().equals(archive.packageName)) {
            return UpdateInstallResult.PACKAGE_INVALID;
        }
        if (archive.getLongVersionCode() <= installed.getLongVersionCode()) {
            return UpdateInstallResult.VERSION_NOT_NEWER;
        }
        Set<String> current = signers(installed.signingInfo);
        Set<String> next = signers(archive.signingInfo);
        // Some Android versions do not report archive signers. The installer still checks them.
        if (current != null && next != null && (current.isEmpty() || !current.equals(next))) {
            return UpdateInstallResult.SIGNATURE_MISMATCH;
        }
        return null;
    }

    private static Set<String> signers(SigningInfo info) {
        Signature[] signatures = info == null ? null : info.getApkContentsSigners();
        if (signatures == null) return null;
        Set<String> hashes = new HashSet<>();
        for (Signature signature : signatures) hashes.add(hex(sha256().digest(signature.toByteArray())));
        return hashes;
    }

    private boolean commit(File apk) {
        PackageInstaller installer = context.getPackageManager().getPackageInstaller();
        int sessionId = -1;
        try {
            PackageInstaller.SessionParams params =
                    new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL);
            params.setSize(apk.length());
            sessionId = installer.createSession(params);
            try (PackageInstaller.Session session = installer.openSession(sessionId)) {
                try (InputStream input = new FileInputStream(apk);
                        OutputStream output = session.openWrite("base.apk", 0, apk.length())) {
                    byte[] buffer = new byte[BUFFER_BYTES];
                    int read;
                    while ((read = input.read(buffer)) >= 0) output.write(buffer, 0, read);
                    session.fsync(output);
                }
                Intent intent = new Intent(context, InstallResultReceiver.class).setAction(UPDATE_ACTION);
                int flags = PendingIntent.FLAG_UPDATE_CURRENT;
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) flags |= PendingIntent.FLAG_MUTABLE;
                session.commit(
                        PendingIntent.getBroadcast(context, sessionId, intent, flags).getIntentSender());
            }
            return true;
        } catch (Exception error) {
            if (sessionId >= 0) {
                try {
                    installer.abandonSession(sessionId);
                } catch (RuntimeException ignored) {
                    // The session is already gone.
                }
            }
            return false;
        }
    }

    private static String hex(byte[] bytes) {
        StringBuilder output = new StringBuilder(bytes.length * 2);
        for (byte value : bytes) output.append(String.format(Locale.US, "%02x", value & 0xff));
        return output.toString();
    }
}

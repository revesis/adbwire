package dev.adbwire.adbwire;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URI;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.Locale;
import java.util.regex.Matcher;
import java.util.regex.Pattern;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** Selects a compatible GitHub release. Incomplete or malformed metadata is never offered. */
final class Updates {
    enum Status { AVAILABLE, UP_TO_DATE, UNAVAILABLE }

    record Release(String tag, String assetName, long size, String sha256, String notes) {}

    record Check(Status status, Release release) {
        static final Check UNAVAILABLE = new Check(Status.UNAVAILABLE, null);
    }

    interface Fetcher { String fetch(String url) throws IOException; }

    record Version(int major, int minor, int patch) implements Comparable<Version> {
        private static final Pattern PATTERN = Pattern.compile("^[vV]?(\\d+)\\.(\\d+)\\.(\\d+)(?:[-+].*)?$");

        static Version parse(String value) {
            Matcher match = PATTERN.matcher(value.trim());
            if (!match.matches()) return null;
            try {
                return new Version(Integer.parseInt(match.group(1)),
                        Integer.parseInt(match.group(2)), Integer.parseInt(match.group(3)));
            } catch (NumberFormatException error) {
                return null;
            }
        }

        @Override
        public int compareTo(Version other) {
            if (major != other.major) return Integer.compare(major, other.major);
            if (minor != other.minor) return Integer.compare(minor, other.minor);
            return Integer.compare(patch, other.patch);
        }
    }

    private static final String API = "https://api.github.com/repos/revesis/adbwire/releases?per_page=20";
    private static final String DOWNLOADS = "https://github.com/revesis/adbwire/releases/download/";
    private static final long MAX_ASSET_BYTES = 256L * 1024 * 1024;
    private static final int MAX_RESPONSE_BYTES = 512 * 1024;
    private static final int MAX_NOTES = 4000;
    private static final Pattern DIGEST = Pattern.compile("^sha256:([0-9a-fA-F]{64})$");
    private static final String[] ASSETS = {"adbwire-android-arm64.apk", "adbwire-android-arm64-debug.apk"};

    private Updates() {}

    static Check check(String installedVersion, Fetcher fetcher) {
        Version current = Version.parse(installedVersion);
        if (current == null) return Check.UNAVAILABLE;
        try {
            JSONArray releases = new JSONArray(fetcher.fetch(API));
            Version bestVersion = null;
            Release best = null;
            for (int i = 0; i < releases.length(); i++) {
                JSONObject item = releases.optJSONObject(i);
                if (item == null || Boolean.TRUE.equals(item.opt("draft"))) continue;
                if (!(item.opt("tag_name") instanceof String tag)) continue;
                Version version = Version.parse(tag);
                JSONArray assets = item.optJSONArray("assets");
                if (version == null || assets == null) continue;
                Release release = select(tag, assets, item.opt("body"));
                if (release != null && (bestVersion == null || version.compareTo(bestVersion) > 0)) {
                    bestVersion = version;
                    best = release;
                }
            }
            if (best == null) return Check.UNAVAILABLE;
            return new Check(bestVersion.compareTo(current) > 0 ? Status.AVAILABLE : Status.UP_TO_DATE, best);
        } catch (IOException | JSONException | RuntimeException error) {
            return Check.UNAVAILABLE;
        }
    }

    private static Release select(String tag, JSONArray assets, Object body) {
        for (String name : ASSETS) {
            for (int i = 0; i < assets.length(); i++) {
                JSONObject item = assets.optJSONObject(i);
                if (item == null || !name.equals(item.opt("name"))) continue;
                if (!item.isNull("state") && !"uploaded".equals(item.opt("state"))) continue;
                Object size = item.opt("size");
                if (!(size instanceof Integer || size instanceof Long)) continue;
                long bytes = ((Number) size).longValue();
                if (bytes <= 0 || bytes > MAX_ASSET_BYTES) continue;
                if (!(item.opt("digest") instanceof String digest)) continue;
                Matcher match = DIGEST.matcher(digest);
                if (!match.matches()) continue;
                if (!(item.opt("browser_download_url") instanceof String url) || !url.startsWith(DOWNLOADS)) continue;
                String notes = body instanceof String text ? text.trim() : "";
                if (notes.length() > MAX_NOTES) notes = notes.substring(0, MAX_NOTES);
                return new Release(tag, name, bytes, match.group(1).toLowerCase(Locale.US), notes);
            }
        }
        return null;
    }

    /** Checks every redirect target before following it. */
    static String fetchFromGitHub(String url) throws IOException {
        URI current = URI.create(url);
        for (int hop = 0; hop < 6; hop++) {
            if (!"https".equals(current.getScheme()) || !allowedHost(current.getHost())) {
                throw new IOException("blocked release source");
            }
            HttpURLConnection connection = (HttpURLConnection) new URL(current.toString()).openConnection();
            try {
                connection.setInstanceFollowRedirects(false);
                connection.setConnectTimeout(10_000);
                connection.setReadTimeout(15_000);
                connection.setRequestProperty("User-Agent", "adbwire-updater");
                connection.setRequestProperty("Accept", "application/vnd.github+json");
                connection.setRequestProperty("X-GitHub-Api-Version", "2022-11-28");
                int code = connection.getResponseCode();
                if (code >= 300 && code < 400) {
                    String location = connection.getHeaderField("Location");
                    if (location == null) throw new IOException("missing redirect");
                    try {
                        current = current.resolve(location);
                    } catch (IllegalArgumentException error) {
                        throw new IOException("invalid redirect");
                    }
                    continue;
                }
                if (code != 200) throw new IOException("http " + code);
                return readBounded(connection.getInputStream());
            } finally {
                connection.disconnect();
            }
        }
        throw new IOException("too many redirects");
    }

    private static boolean allowedHost(String host) {
        return host != null && (host.equals("api.github.com") || host.equals("github.com")
                || host.endsWith(".githubusercontent.com"));
    }

    private static String readBounded(InputStream stream) throws IOException {
        try (InputStream input = stream) {
            ByteArrayOutputStream output = new ByteArrayOutputStream();
            byte[] buffer = new byte[8192];
            int read;
            while ((read = input.read(buffer)) >= 0) {
                output.write(buffer, 0, read);
                if (output.size() > MAX_RESPONSE_BYTES) throw new IOException("oversized response");
            }
            return new String(output.toByteArray(), StandardCharsets.UTF_8);
        }
    }
}

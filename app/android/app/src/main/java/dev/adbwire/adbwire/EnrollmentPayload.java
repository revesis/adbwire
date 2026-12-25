package dev.adbwire.adbwire;

import android.net.Uri;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.util.Base64;
import java.util.zip.GZIPInputStream;
import org.json.JSONException;
import org.json.JSONObject;
import org.json.JSONTokener;

/** Decodes a compact enrollment QR code or link into the bootstrap JSON text. */
final class EnrollmentPayload {
    static final int MAX_BOOTSTRAP_BYTES = 64 * 1024;
    private static final String LINK = "adbwire://enroll?d=";
    private static final String PAYLOAD = "adbwire-enroll:v1:";

    private EnrollmentPayload() {}

    /** Null for anything that is not a well-formed, bounded payload. */
    static String decode(String raw) {
        if (raw == null) return null;
        String text = raw.trim();
        String encoded = null;
        try {
            if (text.startsWith(LINK)) {
                encoded = Uri.parse(text).getQueryParameter("d");
            } else if (text.startsWith(PAYLOAD)) {
                encoded = text.substring(PAYLOAD.length());
            }
            if (encoded == null || encoded.isEmpty() || encoded.length() > 2048) return null;
            byte[] compressed = Base64.getUrlDecoder().decode(encoded);
            if (compressed.length == 0 || compressed.length > 1600) return null;
            byte[] inflated = inflate(compressed);
            if (inflated.length == 0) return null;
            String decoded = StandardCharsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(inflated)).toString();
            return new JSONTokener(decoded).nextValue() instanceof JSONObject ? decoded : null;
        } catch (IOException | JSONException | IllegalArgumentException error) {
            return null;
        }
    }

    private static byte[] inflate(byte[] compressed) throws IOException {
        try (GZIPInputStream input = new GZIPInputStream(new ByteArrayInputStream(compressed))) {
            ByteArrayOutputStream output = new ByteArrayOutputStream();
            byte[] buffer = new byte[4096];
            int read;
            while ((read = input.read(buffer)) >= 0) {
                output.write(buffer, 0, read);
                if (output.size() > MAX_BOOTSTRAP_BYTES) throw new IOException("oversized payload");
            }
            return output.toByteArray();
        }
    }
}

package dev.adbwire.adbwire;

import static org.junit.Assert.*;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.UncheckedIOException;
import java.nio.charset.StandardCharsets;
import java.util.Base64;
import java.util.zip.GZIPOutputStream;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;

@RunWith(RobolectricTestRunner.class)
public class EnrollmentPayloadTest {
    private static String encode(String text) {
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        try (GZIPOutputStream gzip = new GZIPOutputStream(bytes)) {
            gzip.write(text.getBytes(StandardCharsets.UTF_8));
        } catch (IOException error) {
            throw new UncheckedIOException(error);
        }
        return Base64.getUrlEncoder().withoutPadding().encodeToString(bytes.toByteArray());
    }

    static String payload(String text) {
        return "adbwire://enroll?d=" + encode(text);
    }

    @Test
    public void decodesLinksAndPlainPayloads() {
        String json = "{\"token\":\"é\"}";
        assertEquals(json, EnrollmentPayload.decode(payload(json)));
        assertEquals(json, EnrollmentPayload.decode("  adbwire-enroll:v1:" + encode(json) + "\n"));
    }

    @Test
    public void rejectsEverythingElse() {
        for (String bad : new String[] {null, "", "hello", "adbwire://enroll", "adbwire://enroll?d=",
                "adbwire://enroll?d=***", "adbwire://enroll?d=AAAA", "https://enroll?d=" + encode("{}"),
                "adbwire://other?d=" + encode("{}"), payload("[]"), payload("not json"), payload(""),
                payload("{}") + "A".repeat(2100),
                payload("{\"a\":\"" + "x".repeat(70_000) + "\"}")}) { // Small compressed, too large inflated.
            assertNull(bad, EnrollmentPayload.decode(bad));
        }
    }
}

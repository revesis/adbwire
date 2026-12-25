package dev.adbwire.adbwire;

import static org.junit.Assert.*;

import java.io.IOException;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;

@RunWith(RobolectricTestRunner.class)
public class UpdatesTest {
    private static final String APK = "adbwire-android-arm64-debug.apk";
    private static final String SHA = "a".repeat(64);

    private static JSONObject asset(String tag, String name) throws JSONException {
        return new JSONObject().put("name", name).put("size", 159118333).put("state", "uploaded")
                .put("digest", "sha256:" + SHA)
                .put("browser_download_url", "https://github.com/revesis/adbwire/releases/download/" + tag + "/" + name);
    }

    private static JSONObject release(String tag, JSONObject... assets) throws JSONException {
        JSONArray list = new JSONArray();
        for (JSONObject asset : assets) list.put(asset);
        return new JSONObject().put("tag_name", tag).put("draft", false).put("body", " Notes ").put("assets", list);
    }

    private static Updates.Check check(String installed, JSONObject... releases) {
        JSONArray list = new JSONArray();
        for (JSONObject release : releases) list.put(release);
        return Updates.check(installed, url -> list.toString());
    }

    @Test
    public void offersTheNewestReleaseWithDigest() throws JSONException {
        Updates.Check result = check("0.0.1", release("v0.0.1-dev", asset("v0.0.1-dev", APK)),
                release("v0.0.2-dev", asset("v0.0.2-dev", "adbwire-linux-x86_64"), asset("v0.0.2-dev", APK)));
        assertEquals(Updates.Status.AVAILABLE, result.status());
        assertEquals(new Updates.Release("v0.0.2-dev", APK, 159118333, SHA, "Notes"), result.release());
    }

    @Test
    public void versionsCompareNumerically() throws JSONException {
        JSONObject ten = release("v0.0.10-dev", asset("v0.0.10-dev", APK));
        assertEquals(Updates.Status.AVAILABLE, check("0.0.2", ten).status());
        assertEquals(Updates.Status.UP_TO_DATE, check("0.0.10", ten).status());
        assertEquals(Updates.Status.UP_TO_DATE, check("0.0.11", ten).status());
    }

    @Test
    public void skipsDraftAndIncompatibleReleases() throws JSONException {
        Updates.Check result = check("0.0.1",
                release("v0.0.4-dev", asset("v0.0.4-dev", APK)).put("draft", true),
                release("v0.0.3-dev", asset("v0.0.3-dev", "adbwire-linux-x86_64")),
                release("v0.0.2-dev", asset("v0.0.2-dev", APK)));
        assertEquals("v0.0.2-dev", result.release().tag());
    }

    @Test
    public void invalidMetadataFailsClosed() throws JSONException {
        String tag = "v0.0.2-dev";
        JSONObject noDigest = asset(tag, APK);
        noDigest.remove("digest");
        for (JSONObject bad : new JSONObject[] {
                noDigest,
                asset(tag, APK).put("digest", "sha256:1234"),
                asset(tag, APK).put("browser_download_url", "https://example.invalid/update.apk"),
                asset(tag, APK).put("size", 512L * 1024 * 1024),
                asset(tag, APK).put("size", 0),
                asset(tag, APK).put("size", "159118333"),
                asset(tag, APK).put("state", "starter")}) {
            assertEquals(bad.toString(), Updates.Status.UNAVAILABLE, check("0.0.1", release(tag, bad)).status());
        }
        assertEquals(Updates.Status.UNAVAILABLE, check("0.0.1").status());
    }

    @Test
    public void networkJsonAndVersionErrorsStayUnavailable() {
        assertEquals(Updates.Status.UNAVAILABLE,
                Updates.check("0.0.1", url -> { throw new IOException("offline"); }).status());
        assertEquals(Updates.Status.UNAVAILABLE, Updates.check("0.0.1", url -> "not json").status());
        assertEquals(Updates.Status.UNAVAILABLE, Updates.check("0.0.1", url -> "{}").status());
        assertEquals(Updates.Status.UNAVAILABLE,
                Updates.check("", url -> { throw new AssertionError("must not fetch"); }).status());
    }

    @Test
    public void versionParserIsBounded() {
        assertEquals(new Updates.Version(0, 0, 2), Updates.Version.parse("v0.0.2-dev"));
        assertEquals(2, Updates.Version.parse("0.1.2+7").patch());
        for (String bad : new String[] {"v1.2", "v1.2.x", "", "1.2.99999999999"}) {
            assertNull(bad, Updates.Version.parse(bad));
        }
    }

    @Test
    public void fetchRefusesOtherHosts() {
        for (String url : new String[] {"http://api.github.com/", "https://example.invalid/",
                "https://api.github.com.example.invalid/"}) {
            assertThrows(url, IOException.class, () -> Updates.fetchFromGitHub(url));
        }
    }
}

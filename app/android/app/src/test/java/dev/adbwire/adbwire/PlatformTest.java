package dev.adbwire.adbwire;

import static org.junit.Assert.*;

import android.app.Application;
import android.content.Context;
import android.content.Intent;
import android.net.ConnectivityManager;
import android.net.LinkAddress;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.NetworkInfo;
import android.os.Looper;
import androidx.test.core.app.ApplicationProvider;
import dev.adbwire.adbwire.Models.*;
import java.io.File;
import java.io.IOException;
import java.net.InetAddress;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.List;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.shadows.ShadowConnectivityManager;
import org.robolectric.shadows.ShadowNetwork;
import org.robolectric.shadows.ShadowNetworkCapabilities;
import org.robolectric.shadows.ShadowNetworkInfo;
import org.robolectric.util.ReflectionHelpers;
import org.robolectric.util.ReflectionHelpers.ClassParameter;

/** Platform decisions that need neither the native library nor a device. */
@RunWith(RobolectricTestRunner.class)
public class PlatformTest {
    private final Application context = ApplicationProvider.getApplicationContext();
    private final ConnectivityManager manager = context.getSystemService(ConnectivityManager.class);
    private final ShadowConnectivityManager networks = Shadows.shadowOf(manager);

    private void capabilities(Network network, int transport, int... capabilities) {
        NetworkCapabilities caps = ShadowNetworkCapabilities.newInstance();
        Shadows.shadowOf(caps).addTransportType(transport);
        for (int capability : capabilities) Shadows.shadowOf(caps).addCapability(capability);
        networks.setNetworkCapabilities(network, caps);
    }

    private Network addNetwork(int id, int transport, int... capabilities) {
        Network network = ShadowNetwork.newInstance(id);
        networks.addNetwork(network, ShadowNetworkInfo.newInstance(
                NetworkInfo.DetailedState.CONNECTED, ConnectivityManager.TYPE_WIFI, 0, true, true));
        capabilities(network, transport, capabilities);
        return network;
    }

    private static void write(File file, String text) throws IOException {
        Files.write(file.toPath(), text.getBytes(StandardCharsets.UTF_8));
    }

    @Test
    public void relayUsesValidatedDefaultThenCellular() {
        int internet = NetworkCapabilities.NET_CAPABILITY_INTERNET;
        int validated = NetworkCapabilities.NET_CAPABILITY_VALIDATED;
        for (Network other : manager.getAllNetworks()) capabilities(other, NetworkCapabilities.TRANSPORT_WIFI);
        Network local = manager.getActiveNetwork();
        assertNotNull(local);
        capabilities(local, NetworkCapabilities.TRANSPORT_WIFI, internet);
        assertEquals(local, DeviceNetworks.relayNetwork(manager)); // Nothing better exists.
        Network weak = addNetwork(51, NetworkCapabilities.TRANSPORT_CELLULAR, internet);
        assertEquals(weak, DeviceNetworks.relayNetwork(manager));
        Network cellular = addNetwork(52, NetworkCapabilities.TRANSPORT_CELLULAR, internet, validated);
        assertEquals(cellular, DeviceNetworks.relayNetwork(manager));
        Shadows.shadowOf(manager.getNetworkCapabilities(local)).addCapability(validated);
        assertEquals(local, DeviceNetworks.relayNetwork(manager));
    }

    @Test
    public void localAddressSelectsItsOwnNetwork() throws Exception {
        Network wifi = addNetwork(60, NetworkCapabilities.TRANSPORT_WIFI);
        LinkProperties properties = new LinkProperties();
        InetAddress address = InetAddress.getByName("192.0.2.7");
        properties.setLinkAddresses(List.of(ReflectionHelpers.callConstructor(LinkAddress.class,
                ClassParameter.from(InetAddress.class, address), ClassParameter.from(int.class, 24))));
        networks.setLinkProperties(wifi, properties);
        assertEquals(wifi, DeviceNetworks.networkForAddress(manager, address));
        assertNull(DeviceNetworks.networkForAddress(manager, InetAddress.getByName("192.0.2.8")));
    }

    @Test
    public void monitorPublishesAndInvalidatesOnStop() {
        List<NetworkSnapshot> seen = new ArrayList<>();
        NetworkMonitor monitor = new NetworkMonitor(manager, seen::add);
        assertThrows(PlatformException.class, monitor::snapshot);
        monitor.start();
        Shadows.shadowOf(Looper.getMainLooper()).idle();
        assertEquals(1, seen.size());
        long generation = monitor.snapshot().generation();
        assertEquals(generation, monitor.snapshot().generation());
        monitor.stop();
        assertThrows(PlatformException.class, monitor::snapshot);
        monitor.start();
        assertTrue(monitor.snapshot().generation() > generation);
        monitor.stop();
    }

    @Test
    public void savedPortMustBeValid() throws IOException {
        File file = new File(context.getFilesDir(), "local-adbd-port");
        assertNull(LocalDebuggingConnector.localAdbdPort(context));
        for (String bad : new String[] {"", "0", "65536", "-1", "abc", "5555 1"}) {
            write(file, bad);
            assertNull(bad, LocalDebuggingConnector.localAdbdPort(context));
        }
        write(file, "5555\n");
        assertEquals(Integer.valueOf(5555), LocalDebuggingConnector.localAdbdPort(context));
    }

    @Test
    public void relayTargetIsBounded() {
        LocalDebuggingConnector connector = new LocalDebuggingConnector(context);
        assertEquals(-1, connector.openRelaySocket("", 443));
        assertEquals(-1, connector.openRelaySocket("a".repeat(254), 443));
        assertEquals(-1, connector.openRelaySocket("relay.test", 0));
        assertEquals(-1, connector.openRelaySocket("relay.test", 65536));
    }

    @Test
    public void hostTrustFailsClosed() {
        String host = "{\"pinHex\":\"ab\",\"fingerprint\":\"sha256:cd\",\"policy\":\"%s\",\"lastApprovedAt\":7}";
        assertEquals(List.of(new PairedHost("ab", "sha256:cd", HostPolicy.ALLOW_WHILE_RUNNING, 7)),
                DeviceAgent.parseHosts("[" + String.format(host, "allowWhileRunning") + "]"));
        assertEquals(List.of(), DeviceAgent.parseHosts("[]"));
        assertNull(DeviceAgent.parseHosts(null));
        assertNull(DeviceAgent.parseHosts("{}"));
        assertNull(DeviceAgent.parseHosts("[" + String.format(host, "always") + "]"));
        assertNull(DeviceAgent.parseHosts("[{\"pinHex\":\"ab\"}]"));
    }

    @Test
    public void checksumMustBeListedOnceForTheExactAsset() {
        String asset = "adbwire-android-arm64.apk";
        String a = "A".repeat(64);
        String b = "b".repeat(64);
        assertEquals("a".repeat(64), ReleaseUpdater.findChecksum(b + "  other\r\n" + a + " *" + asset + "\n", asset));
        assertNull(ReleaseUpdater.findChecksum(b + "  " + asset + ".sig\n", asset));
        assertNull(ReleaseUpdater.findChecksum(a + "  " + asset + "\n" + b + "  " + asset, asset));
        assertNull(ReleaseUpdater.findChecksum("abc  " + asset, asset));
        assertNull(ReleaseUpdater.findChecksum("", asset));
    }

    @Test
    public void updaterOnlyContactsGitHub() {
        for (String host : new String[] {"github.com", "api.github.com", "objects.githubusercontent.com"}) {
            assertTrue(host, ReleaseUpdater.allowedHost(host));
        }
        for (String host : new String[] {null, "", "github.com.example.invalid", "evilgithubusercontent.com"}) {
            assertFalse(host, ReleaseUpdater.allowedHost(host));
        }
    }

    @Test
    public void agentStartsOnlyWithItsConfiguration() throws IOException {
        assertFalse(DeviceAgentService.requestStart(context));
        assertNull(Shadows.shadowOf(context).getNextStartedService());
        write(new File(context.getFilesDir(), "device-agent.json"), "{}");
        assertTrue(DeviceAgentService.requestStart(context));
        Intent started = Shadows.shadowOf(context).getNextStartedService();
        assertEquals(DeviceAgentService.class.getName(), started.getComponent().getClassName());
        Shadows.shadowOf((android.app.NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE))
                .setNotificationsEnabled(false);
        assertFalse(DeviceAgentService.requestStart(context));
    }
}

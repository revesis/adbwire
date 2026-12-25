package dev.adbwire.adbwire;

/** Called from Rust by name. Both methods return a newly owned, connected socket fd, or -1. */
interface LocalAdbConnector {
    /** Revalidate a local ADB endpoint on every call. */
    int openLocalAdb();

    /** Open one outbound relay socket on the selected internet network. */
    int openRelaySocket(String host, int port);
}

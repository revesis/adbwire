package dev.adbwire.adbwire

/** Platform adapter contract: revalidate a local ADB endpoint on every call.
 *  Return a newly owned, already-connected socket fd, or -1. */
internal interface LocalAdbConnector {
    fun openLocalAdb(): Int

    /** Open one outbound relay socket on the selected internet network. */
    fun openRelaySocket(host: String, port: Int): Int
}

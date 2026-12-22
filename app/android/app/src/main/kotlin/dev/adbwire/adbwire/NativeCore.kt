package dev.adbwire.adbwire

internal object NativeCore {
    init {
        System.loadLibrary("adbwire")
    }

    external fun version(): String
    external fun demo(action: Int, revision: Long, elapsedMs: Long): LongArray?
    external fun startTimer(): Boolean
    external fun timerTicks(): Long
    external fun stopTimer()

    external fun matchesLocal(
        candidate: ByteArray,
        scope: Int,
        port: Int,
        assigned: ByteArray,
        interfaceIndex: Int
    ): Boolean
}

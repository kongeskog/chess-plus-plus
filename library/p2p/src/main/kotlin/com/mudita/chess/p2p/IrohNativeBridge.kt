package com.mudita.chess.p2p

object IrohNativeBridge {

    val isAvailable: Boolean = try {
        System.loadLibrary("chesspp_iroh")
        true
    } catch (_: UnsatisfiedLinkError) {
        false
    }

    @JvmStatic
    external fun nativeInit(keyDir: String): String

    @JvmStatic
    external fun nativeGenerateRoomCode(): String

    @JvmStatic
    external fun nativeHostRoom(
        code: String,
        playerName: String,
        colorPref: String,
        clockOn: Boolean,
        clockMinutes: Int,
        clockIncrementSec: Int
    ): String

    @JvmStatic
    external fun nativeJoinRoom(target: String, playerName: String): String

    @JvmStatic
    external fun nativeQuickMatch(
        playerName: String,
        clockOn: Boolean,
        clockMinutes: Int,
        clockIncrementSec: Int
    ): String

    @JvmStatic
    external fun nativeSendJson(json: String): String

    @JvmStatic
    external fun nativePollEvent(timeoutMs: Int): String

    @JvmStatic
    external fun nativeDisconnect()

    @JvmStatic
    external fun nativeNetworkChange()

    @JvmStatic
    external fun nativeStartPresence(status: String): String

    @JvmStatic
    external fun nativeSetPresenceStatus(status: String)

    @JvmStatic
    external fun nativeStopPresence()
}

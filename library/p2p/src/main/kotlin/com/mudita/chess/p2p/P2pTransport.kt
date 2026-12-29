package com.mudita.chess.p2p

interface P2pTransport {
    val isAvailable: Boolean
    fun init(keyDir: String): String
    fun generateRoomCode(): String
    fun hostRoom(
        code: String,
        playerName: String,
        colorPref: String,
        clockOn: Boolean,
        clockMinutes: Int,
        clockIncrementSec: Int
    ): String

    fun joinRoom(target: String, playerName: String): String
    fun quickMatch(
        playerName: String,
        clockOn: Boolean,
        clockMinutes: Int,
        clockIncrementSec: Int
    ): String

    fun sendJson(json: String): String
    fun pollEvent(timeoutMs: Int): String
    fun disconnect()
    fun networkChange()
    fun startPresence(status: String): String = "OK"
    fun setPresenceStatus(status: String) = Unit
    fun stopPresence() = Unit
}

internal object NativeP2pTransport : P2pTransport {
    override val isAvailable: Boolean
        get() = IrohNativeBridge.isAvailable

    override fun init(keyDir: String): String = IrohNativeBridge.nativeInit(keyDir)
    override fun generateRoomCode(): String = IrohNativeBridge.nativeGenerateRoomCode()
    override fun hostRoom(
        code: String,
        playerName: String,
        colorPref: String,
        clockOn: Boolean,
        clockMinutes: Int,
        clockIncrementSec: Int
    ): String = IrohNativeBridge.nativeHostRoom(
        code,
        playerName,
        colorPref,
        clockOn,
        clockMinutes,
        clockIncrementSec
    )

    override fun joinRoom(target: String, playerName: String): String =
        IrohNativeBridge.nativeJoinRoom(target, playerName)

    override fun quickMatch(
        playerName: String,
        clockOn: Boolean,
        clockMinutes: Int,
        clockIncrementSec: Int
    ): String = IrohNativeBridge.nativeQuickMatch(
        playerName,
        clockOn,
        clockMinutes,
        clockIncrementSec
    )

    override fun sendJson(json: String): String = IrohNativeBridge.nativeSendJson(json)
    override fun pollEvent(timeoutMs: Int): String = IrohNativeBridge.nativePollEvent(timeoutMs)
    override fun disconnect() = IrohNativeBridge.nativeDisconnect()
    override fun networkChange() = IrohNativeBridge.nativeNetworkChange()
    override fun startPresence(status: String): String = IrohNativeBridge.nativeStartPresence(status)
    override fun setPresenceStatus(status: String) = IrohNativeBridge.nativeSetPresenceStatus(status)
    override fun stopPresence() = IrohNativeBridge.nativeStopPresence()
}

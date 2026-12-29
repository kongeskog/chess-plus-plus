package com.mudita.chess.p2p

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

enum class OnlineColorPref(val wireValue: String) {
    WHITE("white"),
    BLACK("black"),
    RANDOM("random")
}

data class OnlineMatchInfo(
    val gameId: String,
    val localSideIsWhite: Boolean,
    val opponentId: String,
    val opponentName: String,
    val isHost: Boolean,
    val clockOn: Boolean,
    val clockMinutes: Int,
    val clockIncrementSec: Int
)

data class OnlinePresence(
    val online: Int = 0,
    val searching: Int = 0,
    val isReady: Boolean = false
)

sealed interface OnlineLobbyState {
    data object Idle : OnlineLobbyState
    data class Connecting(val message: String = "") : OnlineLobbyState
    data class Searching(val message: String = "") : OnlineLobbyState
    data class Hosting(val code: String, val endpointId: String = "", val isReady: Boolean = false) : OnlineLobbyState
    data class Joining(val target: String, val message: String = "") : OnlineLobbyState
    data class Matched(val match: OnlineMatchInfo) : OnlineLobbyState
    data class Error(val message: String) : OnlineLobbyState
}

sealed interface OnlineGameEvent {
    data class MoveReceived(
        val seq: Int,
        val lan: String,
        val whiteMs: Long?,
        val blackMs: Long?
    ) : OnlineGameEvent

    data class MoveAck(val seq: Int) : OnlineGameEvent
    data object DrawOffered : OnlineGameEvent
    data object DrawAccepted : OnlineGameEvent
    data object DrawDeclined : OnlineGameEvent
    data object OpponentResigned : OnlineGameEvent
    data object RematchOffered : OnlineGameEvent
    data class RematchAccepted(val gameId: String, val localSideIsWhite: Boolean) : OnlineGameEvent
    data class SyncState(
        val gameId: String,
        val moves: List<String>,
        val whiteMs: Long?,
        val blackMs: Long?
    ) : OnlineGameEvent

    data class Disconnected(val reason: String) : OnlineGameEvent
}

@Serializable
internal data class NativeEventWire(
    val event: String = "",
    val state: String = "",
    val message: String = "",
    val code: String = "",
    @SerialName("endpoint_id") val endpointId: String = "",
    @SerialName("game_id") val gameId: String = "",
    @SerialName("local_side") val localSide: String = "",
    @SerialName("opponent_id") val opponentId: String = "",
    @SerialName("opponent_name") val opponentName: String = "",
    @SerialName("is_host") val isHost: Boolean = false,
    @SerialName("clock_on") val clockOn: Boolean = false,
    @SerialName("clock_minutes") val clockMinutes: Int = 10,
    @SerialName("clock_increment_sec") val clockIncrementSec: Int = 0,
    val seq: Int = 0,
    val lan: String = "",
    @SerialName("white_ms") val whiteMs: Long? = null,
    @SerialName("black_ms") val blackMs: Long? = null,
    val moves: List<String> = emptyList(),
    val reason: String = "",
    val online: Int = 0,
    val searching: Int = 0
)

@Serializable
internal data class WireOutgoing(
    val type: String,
    val seq: Int? = null,
    val lan: String? = null,
    @SerialName("white_ms") val whiteMs: Long? = null,
    @SerialName("black_ms") val blackMs: Long? = null,
    @SerialName("game_id") val gameId: String? = null,
    @SerialName("accepter_side") val accepterSide: String? = null,
    val moves: List<String>? = null
)

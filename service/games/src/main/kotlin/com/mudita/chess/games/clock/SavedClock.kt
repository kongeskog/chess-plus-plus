package com.mudita.chess.games.clock

import kotlinx.serialization.Serializable

@Serializable
data class ClockTimes(
    val whiteMillis: Long,
    val blackMillis: Long
)

/**
 * The clock of the current game as it is kept on the phone, beside the game's moves.
 *
 * [turns] holds both times after each move, the start included, and [times] how they stand now.
 */
@Serializable
data class SavedClock(
    val incrementMillis: Long,
    val times: ClockTimes,
    val turns: List<ClockTimes>
) {
    companion object {
        private const val SECOND_MILLIS = 1_000L
        private const val MINUTE_MILLIS = 60_000L

        fun new(minutes: Int, incrementSeconds: Int): SavedClock {
            val full = minutes * MINUTE_MILLIS
            val times = ClockTimes(whiteMillis = full, blackMillis = full)
            return SavedClock(incrementMillis = incrementSeconds * SECOND_MILLIS, times = times, turns = listOf(times))
        }
    }
}

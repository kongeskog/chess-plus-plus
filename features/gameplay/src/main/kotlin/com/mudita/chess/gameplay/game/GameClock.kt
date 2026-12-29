package com.mudita.chess.gameplay.game

import com.github.bhlangonijr.chesslib.Side
import com.github.bhlangonijr.chesslib.Side.BLACK
import com.github.bhlangonijr.chesslib.Side.WHITE
import com.mudita.chess.games.clock.ClockTimes
import com.mudita.chess.games.clock.SavedClock

/**
 * The chess clock of a two-player game: a time for each player, of which only the one to move
 * loses any, and a few seconds given back after each move if the players chose that.
 *
 * White's time starts with the first move, not when the board appears, so sitting down and
 * handing the phone over cost nobody anything.
 *
 * It keeps both times as they stood after every move. Taking a move back puts the clock back to
 * where it was then, so an undo neither costs time nor earns any, and a game lost on time can be
 * taken up again from the move before.
 *
 * Not thread-safe: it is used from the main thread only.
 */
internal class GameClock(
    saved: SavedClock,
    /** Milliseconds that never jump and that go on counting while the phone sleeps. */
    private val now: () -> Long
) {
    private val incrementMillis = saved.incrementMillis

    /** turns[n] is how both times stood once n moves had been played; there is always turns[0]. */
    private val turns = saved.turns.toMutableList()
    private var times = saved.times
    private var runningSince: Long? = null

    val movesPlayed: Int
        get() = turns.lastIndex

    /** Whose time runs. Read off the number of moves, so it passes on the moment a move is confirmed. */
    val sideToMove: Side
        get() = if (movesPlayed % 2 == 0) WHITE else BLACK

    /** The player whose time is gone, or null while both have some left. */
    val outOfTime: Side?
        get() = sideToMove.takeIf { remaining(it) <= 0 }

    fun remaining(side: Side): Long {
        val spent = if (side == sideToMove) runningSince?.let { now() - it } ?: 0 else 0
        return (times.of(side) - spent).coerceAtLeast(0)
    }

    /** Starts the time of the player to move. Before the first move there is nothing to start. */
    fun run() {
        if (runningSince == null && movesPlayed > 0) runningSince = now()
    }

    fun pause() {
        settle()
        runningSince = null
    }

    /** Follows the board to [count] moves: forward as they are played, back as they are taken back. */
    fun onMovesPlayed(count: Int) {
        if (count == movesPlayed) return
        settle()
        while (movesPlayed < count) {
            // White's first move was not timed, so it earns nothing either.
            if (movesPlayed > 0) times = times.plus(sideToMove, incrementMillis)
            turns += times
        }
        if (movesPlayed > count) {
            while (movesPlayed > count) turns.removeAt(turns.lastIndex)
            times = turns.last()
        }
        if (movesPlayed == 0) runningSince = null
    }

    fun toSaved(): SavedClock {
        settle()
        return SavedClock(incrementMillis = incrementMillis, times = times, turns = turns.toList())
    }

    /** Reconciles remaining clock values from the peer's authoritative move timestamp. */
    fun syncRemaining(whiteMs: Long?, blackMs: Long?) {
        settle()
        val updated = times.copy(
            whiteMillis = whiteMs?.coerceAtLeast(0L) ?: times.whiteMillis,
            blackMillis = blackMs?.coerceAtLeast(0L) ?: times.blackMillis
        )
        times = updated
        if (turns.isNotEmpty()) {
            turns[turns.lastIndex] = updated
        }
    }

    /** Takes what the running clock has used up so far off the player's time. */
    private fun settle() {
        val since = runningSince ?: return
        val at = now()
        times = times.plus(sideToMove, -(at - since))
        runningSince = at
    }

    private fun ClockTimes.of(side: Side) = if (side == WHITE) whiteMillis else blackMillis

    private fun ClockTimes.plus(side: Side, millis: Long) = when (side) {
        WHITE -> copy(whiteMillis = (whiteMillis + millis).coerceAtLeast(0))
        BLACK -> copy(blackMillis = (blackMillis + millis).coerceAtLeast(0))
    }

    companion object {
        private const val SECOND = 1_000L
        private const val MINUTE_SECONDS = 60L
        private const val HOUR_SECONDS = 3_600L

        /** Rounded up to whole seconds, so a full clock reads full and 0:00 means the time is gone. */
        fun format(millis: Long): String {
            val seconds = wholeSeconds(millis)
            val hours = seconds / HOUR_SECONDS
            val minutes = seconds % HOUR_SECONDS / MINUTE_SECONDS
            val rest = (seconds % MINUTE_SECONDS).toString().padStart(2, '0')
            return if (hours > 0) "$hours:${minutes.toString().padStart(2, '0')}:$rest" else "$minutes:$rest"
        }

        /** How long until [format] reads differently: the panel is drawn once a second and no more. */
        fun millisToNextSecond(millis: Long): Long =
            (millis - (wholeSeconds(millis) - 1) * SECOND).coerceAtLeast(1)

        private fun wholeSeconds(millis: Long) = (millis + SECOND - 1) / SECOND
    }
}

package com.mudita.chess.gameplay.game

/** A running count of milliseconds that setting the phone's own clock does not change. */
internal fun interface ElapsedTime {
    fun millis(): Long
}

package com.mudita.chess.gameoptions.model

/** The times a clock can be set to, in the steps the options screen moves through. */
object ClockChoices {
    /** Minutes for each player. */
    val MINUTES = listOf(1, 3, 5, 10, 15, 20, 30, 45, 60, 90, 120)

    /** Seconds given back after each move. */
    val INCREMENT_SECONDS = listOf(0, 1, 2, 3, 5, 10, 15, 20, 30, 60)

    /** The choice after [current], or [current] itself when there is none. */
    fun List<Int>.next(current: Int): Int = firstOrNull { it > current } ?: current

    /** The choice before [current], or [current] itself when there is none. */
    fun List<Int>.previous(current: Int): Int = lastOrNull { it < current } ?: current
}

package com.mudita.chess.gameoptions.model

data class GameOptions(
    val isMoveSuggestionsOn: Boolean,
    val isPlayerWhite: Boolean,
    val difficultyLevel: DifficultyLevel,
    val isTwoPlayerMode: Boolean = false,
    /** Two-player only: play with a clock. The times below are kept while it is off. */
    val isClockOn: Boolean = false,
    /** Minutes each player has. */
    val clockMinutes: Int = 10,
    /** Seconds a player gets back after each move. */
    val clockIncrementSeconds: Int = 0
) {
    companion object {
        val DEFAULT = GameOptions(
            isMoveSuggestionsOn = true,
            isPlayerWhite = true,
            difficultyLevel = DifficultyLevel(1),
            isTwoPlayerMode = false
        )
    }
}

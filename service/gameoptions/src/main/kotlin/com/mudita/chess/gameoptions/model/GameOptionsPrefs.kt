package com.mudita.chess.gameoptions.model

import kotlinx.serialization.Serializable

@Serializable
internal data class GameOptionsPrefs(
    val isMoveSuggestionsOn: Boolean,
    val isPlayerWhite: Boolean,
    val difficultyLevel: Int,
    val isTwoPlayerMode: Boolean = false,
    val isClockOn: Boolean = false,
    val clockMinutes: Int = 10,
    val clockIncrementSeconds: Int = 0
)

package com.mudita.chess.games.clock

import kotlinx.serialization.Serializable

/** What the clock's file holds: nothing for a game without a clock. */
@Serializable
internal data class SavedClockPrefs(
    val clock: SavedClock? = null
)

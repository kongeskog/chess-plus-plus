package com.mudita.chess.games.usecase

import com.mudita.chess.coroutines.resultOf
import com.mudita.chess.games.clock.SavedClock
import com.mudita.chess.games.clock.SavedClockPrefs
import com.mudita.chess.preferences.ComplexPreferences
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.withContext

/** Keeps the clock beside the current game; null for a game without one. */
class SaveGameClockUseCase internal constructor(
    private val preferences: ComplexPreferences<SavedClockPrefs>,
    private val ioDispatcher: CoroutineDispatcher
) {
    suspend operator fun invoke(clock: SavedClock?): Result<Unit> = withContext(ioDispatcher) {
        resultOf { preferences.put { SavedClockPrefs(clock) } }
    }
}

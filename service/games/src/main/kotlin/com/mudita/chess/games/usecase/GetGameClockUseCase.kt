package com.mudita.chess.games.usecase

import com.mudita.chess.coroutines.resultOf
import com.mudita.chess.games.clock.SavedClock
import com.mudita.chess.games.clock.SavedClockPrefs
import com.mudita.chess.preferences.ComplexPreferences
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.withContext

/** The clock of the current game, or null if it is played without one. */
class GetGameClockUseCase internal constructor(
    private val preferences: ComplexPreferences<SavedClockPrefs>,
    private val ioDispatcher: CoroutineDispatcher
) {
    suspend operator fun invoke(): Result<SavedClock?> = withContext(ioDispatcher) {
        resultOf { preferences.get()?.clock }
    }
}

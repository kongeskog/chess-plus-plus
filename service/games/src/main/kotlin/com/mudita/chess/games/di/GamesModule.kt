package com.mudita.chess.games.di

import com.mudita.chess.coroutines.di.DispatcherQualifierName.IO
import com.mudita.chess.games.clock.SavedClockPrefs
import com.mudita.chess.games.repository.GamesRepository
import com.mudita.chess.games.repository.GamesRepositoryImpl
import com.mudita.chess.games.usecase.GetCurrentGameMovesUseCase
import com.mudita.chess.games.usecase.GetGameClockUseCase
import com.mudita.chess.games.usecase.HasCurrentGameUseCase
import com.mudita.chess.games.usecase.RemoveCurrentGameUseCase
import com.mudita.chess.games.usecase.SaveCurrentGameMovesUseCase
import com.mudita.chess.games.usecase.SaveGameClockUseCase
import com.mudita.chess.preferences.PreferencesFactory
import org.koin.core.module.Module
import org.koin.core.module.dsl.factoryOf
import org.koin.core.qualifier.named
import org.koin.dsl.module

val gamesModule = module {
    single<GamesRepository> {
        GamesRepositoryImpl(
            database = get(),
            ioDispatcher = get(named(IO))
        )
    }
    single(named(GAME_CLOCK_PREFERENCES)) {
        get<PreferencesFactory>().create(
            name = GAME_CLOCK_PREFERENCES,
            type = SavedClockPrefs::class.java,
            initialValue = SavedClockPrefs()
        )
    }
    useCases()
}

private fun Module.useCases() {
    factoryOf(::HasCurrentGameUseCase)
    factory { GetCurrentGameMovesUseCase(get(), get(named(IO))) }
    factory { SaveCurrentGameMovesUseCase(get(), get(named(IO))) }
    factoryOf(::RemoveCurrentGameUseCase)
    factory { GetGameClockUseCase(get(named(GAME_CLOCK_PREFERENCES)), get(named(IO))) }
    factory { SaveGameClockUseCase(get(named(GAME_CLOCK_PREFERENCES)), get(named(IO))) }
}

private const val GAME_CLOCK_PREFERENCES = "game_clock_preferences"

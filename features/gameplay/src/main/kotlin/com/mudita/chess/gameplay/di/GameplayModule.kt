package com.mudita.chess.gameplay.di

import android.os.SystemClock
import com.mudita.chess.coroutines.di.DispatcherQualifierName.IO
import com.mudita.chess.gameplay.GameplayMapper
import com.mudita.chess.gameplay.GameplayRouteProvider
import com.mudita.chess.gameplay.GameplayUiEvents
import com.mudita.chess.gameplay.GameplayViewModel
import com.mudita.chess.gameplay.game.MoveResultNotifier
import com.mudita.chess.gameplay.game.ChessBoard
import com.mudita.chess.gameplay.game.ComputerParticipant
import com.mudita.chess.gameplay.game.ElapsedTime
import com.mudita.chess.gameplay.game.Game
import com.mudita.chess.gameplay.game.GameFactory
import com.mudita.chess.gameplay.game.PlayerParticipant
import com.mudita.chess.gameplay.game.RemoteParticipant
import com.mudita.chess.gameplay.usecase.GetComputerMoveUseCase
import org.koin.core.module.dsl.factoryOf
import org.koin.core.module.dsl.viewModel
import org.koin.core.qualifier.named
import org.koin.dsl.module

val gameplayModule = module {
    factoryOf(::GameplayRouteProvider)
    factoryOf(::GameplayMapper)
    factoryOf(::GameplayUiEvents)

    factory { params ->
        ChessBoard(
            isPiecesPositionReady = params.get(),
            topParticipantSide = params.get(),
            movesPerUndo = params.get(),
            requireCheckAcknowledge = params.getOrNull() ?: true
        )
    }
    factory { params ->
        MoveResultNotifier(
            board = params.get(),
            uiEvents = params.get(),
            requireCheckAcknowledge = params.getOrNull() ?: true
        )
    }
    factory { params ->
        PlayerParticipant(
            side = params.get(),
            board = params.get(),
            moveResultNotifier = params.get(),
            uiEvents = params.get(),
            mapper = get(),
            onLocalMoveConfirmed = params.getOrNull()
        )
    }
    factory { params ->
        RemoteParticipant(
            side = params.get(),
            board = params.get(),
            moveResultNotifier = params.get(),
            matchManager = get(),
            onRemoteClockSync = params.getOrNull() ?: { _, _ -> }
        )
    }
    factory { params ->
        ComputerParticipant(
            side = params.get(),
            board = params.get(),
            moveResultNotifier = params.get(),
            engine = get(),
            getComputerMoveUseCase = get()
        )
    }

    factory { params ->
        Game(
            board = params.get(),
            whiteParticipant = params.get(),
            blackParticipant = params.get(),
            ioDispatcher = get(named(IO))
        )
    }
    factoryOf(::GameFactory)
    factory { ElapsedTime(SystemClock::elapsedRealtime) }

    factory { GetComputerMoveUseCase(get(), get(named(IO))) }
    viewModel {
        GameplayViewModel(
            args = get(),
            savedStateHandle = get(),
            mapper = get(),
            uiEvents = get(),
            getGameOptionsUseCase = get(),
            saveGameOptionsUseCase = get(),
            getCurrentGameMovesUseCase = get(),
            saveCurrentGameMovesUseCase = get(),
            removeCurrentGameUseCase = get(),
            addToGameStatisticsUseCase = get(),
            getGameClockUseCase = get(),
            saveGameClockUseCase = get(),
            elapsedTime = get(),
            dispatchers = get(),
            gameFactory = get(),
            onlineMatchManager = get()
        )
    }
}

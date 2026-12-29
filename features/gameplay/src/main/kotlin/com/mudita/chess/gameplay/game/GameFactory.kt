package com.mudita.chess.gameplay.game

import com.github.bhlangonijr.chesslib.Side
import com.github.bhlangonijr.chesslib.Side.BLACK
import com.github.bhlangonijr.chesslib.Side.WHITE
import com.mudita.chess.gameplay.GameplayUiEvents
import org.koin.core.component.KoinComponent
import org.koin.core.component.get
import org.koin.core.parameter.parameterArrayOf
import org.koin.core.parameter.parametersOf

internal class GameFactory : KoinComponent {

    fun createPlayerVsComputer(
        playerSide: Side,
        isPiecesPositionReady: Boolean,
        uiEvents: GameplayUiEvents
    ): Game {
        val computerSide = playerSide.flip()
        val board = get<ChessBoard> { parametersOf(isPiecesPositionReady, computerSide, ChessBoard.COMPLETE_ROUND_MOVES_COUNT) }
        val moveResultNotifier = get<MoveResultNotifier> { parametersOf(board, uiEvents) }
        val participants = listOf(
            get<PlayerParticipant> { parametersOf(playerSide, board, moveResultNotifier, uiEvents) },
            get<ComputerParticipant> { parametersOf(computerSide, board, moveResultNotifier) }
        ).associateBy { it.side }
        return get<Game> {
            parameterArrayOf(board, participants.getValue(WHITE), participants.getValue(BLACK), moveResultNotifier)
        }
    }

    fun createTwoPlayerLocal(
        isPiecesPositionReady: Boolean,
        uiEvents: GameplayUiEvents
    ): Game {
        // Fixed orientation, no per-move flipping: Black always on top, White always on bottom,
        // matching how a real board sits between two people playing over the board.
        val board = get<ChessBoard> { parametersOf(isPiecesPositionReady, BLACK, 1) }
        val moveResultNotifier = get<MoveResultNotifier> { parametersOf(board, uiEvents) }
        val participants = listOf(
            get<PlayerParticipant> { parametersOf(WHITE, board, moveResultNotifier, uiEvents) },
            get<PlayerParticipant> { parametersOf(BLACK, board, moveResultNotifier, uiEvents) }
        ).associateBy { it.side }
        return get<Game> {
            parameterArrayOf(board, participants.getValue(WHITE), participants.getValue(BLACK), moveResultNotifier)
        }
    }

    fun createOnline(
        localSide: Side,
        uiEvents: GameplayUiEvents,
        onLocalMoveConfirmed: (seq: Int, lan: String) -> Unit,
        onRemoteClockSync: (whiteMs: Long?, blackMs: Long?) -> Unit
    ): Game {
        val remoteSide = localSide.flip()
        val board = get<ChessBoard> { parametersOf(true, remoteSide, 1, false) }
        val moveResultNotifier = get<MoveResultNotifier> { parametersOf(board, uiEvents, false) }
        val local = get<PlayerParticipant> {
            parametersOf(localSide, board, moveResultNotifier, uiEvents, onLocalMoveConfirmed)
        }
        val remote = get<RemoteParticipant> {
            parametersOf(remoteSide, board, moveResultNotifier, onRemoteClockSync)
        }
        val participants = listOf(local, remote).associateBy { it.side }
        return get<Game> {
            parameterArrayOf(board, participants.getValue(WHITE), participants.getValue(BLACK), moveResultNotifier)
        }
    }
}

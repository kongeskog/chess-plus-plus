package com.mudita.chess.gameplay.game

import com.github.bhlangonijr.chesslib.Side
import com.github.bhlangonijr.chesslib.move.Move
import com.mudita.chess.gameoptions.model.GameOptions
import com.mudita.chess.p2p.OnlineGameEvent
import com.mudita.chess.p2p.OnlineMatchManager
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.filterIsInstance
import kotlinx.coroutines.flow.launchIn
import kotlinx.coroutines.flow.onEach
import kotlinx.coroutines.plus
import logcat.logcat
import kotlin.coroutines.coroutineContext

/**
 * Remote opponent connected peer-to-peer over Iroh QUIC.
 * Buffers incoming moves from [OnlineMatchManager.gameEvents] so moves sent immediately after
 * match setup or while animating are never dropped, validates every move against chesslib's legal
 * move generator, and applies a brief highlight so the move is easy to spot on E-Ink.
 */
internal class RemoteParticipant(
    override val side: Side,
    private val board: ChessBoard,
    private val moveResultNotifier: MoveResultNotifier,
    private val matchManager: OnlineMatchManager,
    private val onRemoteClockSync: (whiteMs: Long?, blackMs: Long?) -> Unit = { _, _ -> }
) : Participant {

    private val incomingMoves = Channel<OnlineGameEvent.MoveReceived>(Channel.UNLIMITED)
    private var collectorScope: CoroutineScope? = null

    override suspend fun setup(options: GameOptions) {
        val scope = CoroutineScope(coroutineContext) + SupervisorJob()
        matchManager.gameEvents
            .filterIsInstance<OnlineGameEvent.MoveReceived>()
            .onEach { incomingMoves.trySend(it) }
            .launchIn(scope)
        collectorScope = scope
    }

    override suspend fun doMove() {
        val expectedSeq = board.moves.size + 1
        var legalMove: Move? = null
        var syncedEvent: OnlineGameEvent.MoveReceived? = null

        while (legalMove == null) {
            val event = incomingMoves.receive()
            if (event.seq < expectedSeq) {
                logcat { "Ignoring duplicate remote move seq=${event.seq}, expected=$expectedSeq" }
                continue
            }
            val parsed = runCatching { Move(event.lan, side) }.getOrNull()
            if (parsed == null) {
                logcat { "Ignoring malformed remote move LAN=${event.lan}" }
                continue
            }
            val legal = board.getLegalMoves(parsed.from).firstOrNull {
                it.from == parsed.from && it.to == parsed.to && it.promotion == parsed.promotion
            }
            if (legal == null) {
                logcat { "Ignoring illegal remote move LAN=${event.lan} at seq=${event.seq}" }
                continue
            }
            legalMove = legal
            syncedEvent = event
        }

        val move = legalMove
        try {
            board.setHighlighted(move.from)
            delay(REMOTE_SELECTION_DELAY_MILLIS)
        } catch (ex: CancellationException) {
            board.clearHighlighted()
            throw ex
        }

        try {
            board.update {
                doUnconfirmedMove(move)
                setHighlighted(move.to)
            }
            delay(REMOTE_SELECTION_DELAY_MILLIS)
        } catch (ex: CancellationException) {
            board.update {
                undoUnconfirmedMove()
                clearHighlighted()
            }
            throw ex
        }

        val moveResult = board.update {
            clearHighlighted()
            confirmMove()
        }
        syncedEvent?.let { onRemoteClockSync(it.whiteMs, it.blackMs) }
        moveResultNotifier.maybeNotifyCheck(moveResult)
    }

    override suspend fun cleanup() {
        collectorScope?.cancel()
        incomingMoves.close()
    }

    private companion object {
        const val REMOTE_SELECTION_DELAY_MILLIS = 220L
    }
}

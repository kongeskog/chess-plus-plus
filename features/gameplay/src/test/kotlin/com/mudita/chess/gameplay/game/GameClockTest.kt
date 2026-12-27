package com.mudita.chess.gameplay.game

import com.github.bhlangonijr.chesslib.Side.BLACK
import com.github.bhlangonijr.chesslib.Side.WHITE
import com.google.common.truth.Truth.assertThat
import com.mudita.chess.games.clock.ClockTimes
import com.mudita.chess.games.clock.SavedClock
import org.junit.jupiter.api.Test
import org.junit.jupiter.params.ParameterizedTest
import org.junit.jupiter.params.provider.CsvSource

internal class GameClockTest {

    private var now = 1_000_000L
    private val tested = clock(minutes = 5, incrementSeconds = 3)

    private fun clock(minutes: Int, incrementSeconds: Int) =
        GameClock(SavedClock.new(minutes = minutes, incrementSeconds = incrementSeconds), now = { now })

    private fun GameClock.times() = remaining(WHITE) to remaining(BLACK)

    @Test
    fun `nobody loses time before the first move`() {
        tested.run()
        now += 60_000

        assertThat(tested.times()).isEqualTo(300_000L to 300_000L)
    }

    @Test
    fun `the first move earns nothing and starts the other player's time`() {
        tested.onMovesPlayed(1)
        tested.run()
        now += 10_000

        assertThat(tested.sideToMove).isEqualTo(BLACK)
        assertThat(tested.times()).isEqualTo(300_000L to 290_000L)
    }

    @Test
    fun `a timed move gives the seconds back to the player who made it`() {
        tested.onMovesPlayed(1)
        tested.run()
        now += 10_000
        tested.onMovesPlayed(2)
        now += 4_000

        assertThat(tested.times()).isEqualTo(296_000L to 293_000L)
    }

    @Test
    fun `a paused clock stands still`() {
        tested.onMovesPlayed(1)
        tested.run()
        now += 10_000
        tested.pause()
        now += 3_600_000

        assertThat(tested.times()).isEqualTo(300_000L to 290_000L)

        tested.run()
        now += 1_000
        assertThat(tested.times()).isEqualTo(300_000L to 289_000L)
    }

    @Test
    fun `taking a move back puts both times back to where they were`() {
        tested.onMovesPlayed(1)
        tested.run()
        now += 10_000
        tested.onMovesPlayed(2)
        now += 20_000
        tested.onMovesPlayed(1)

        assertThat(tested.sideToMove).isEqualTo(BLACK)
        assertThat(tested.times()).isEqualTo(300_000L to 300_000L)
    }

    @Test
    fun `playing and undoing the same move again and again earns no time`() {
        tested.onMovesPlayed(1)
        tested.run()
        repeat(20) {
            tested.onMovesPlayed(2)
            tested.onMovesPlayed(1)
        }

        assertThat(tested.times()).isEqualTo(300_000L to 300_000L)
    }

    @Test
    fun `undoing the first move stops the clock`() {
        tested.onMovesPlayed(1)
        tested.run()
        now += 10_000
        tested.onMovesPlayed(0)
        now += 10_000

        assertThat(tested.times()).isEqualTo(300_000L to 300_000L)
    }

    @Test
    fun `the player to move is out of time when the time is gone and not before`() {
        tested.onMovesPlayed(1)
        tested.run()
        now += 299_999
        assertThat(tested.outOfTime).isNull()

        now += 1
        assertThat(tested.outOfTime).isEqualTo(BLACK)
        now += 5_000
        assertThat(tested.remaining(BLACK)).isEqualTo(0)
    }

    @Test
    fun `a saved clock goes on where it was left`() {
        tested.onMovesPlayed(1)
        tested.run()
        now += 10_000
        tested.onMovesPlayed(2)
        now += 5_000
        val saved = tested.toSaved()

        now = 77L
        val restored = GameClock(saved, now = { now })

        assertThat(restored.times()).isEqualTo(295_000L to 293_000L)
        assertThat(restored.sideToMove).isEqualTo(WHITE)
        restored.onMovesPlayed(1)
        assertThat(restored.times()).isEqualTo(300_000L to 300_000L)
    }

    @Test
    fun `a saved clock that is a move behind the board catches up`() {
        tested.onMovesPlayed(1)
        val restored = GameClock(tested.toSaved(), now = { now })

        restored.onMovesPlayed(2)

        assertThat(restored.sideToMove).isEqualTo(WHITE)
        assertThat(restored.times()).isEqualTo(300_000L to 303_000L)
    }

    @Test
    fun `a new clock has the time asked for`() {
        assertThat(SavedClock.new(minutes = 90, incrementSeconds = 30)).isEqualTo(
            SavedClock(
                incrementMillis = 30_000,
                times = ClockTimes(5_400_000, 5_400_000),
                turns = listOf(ClockTimes(5_400_000, 5_400_000))
            )
        )
    }

    @ParameterizedTest
    @CsvSource(
        "0, 0:00", "1, 0:01", "1000, 0:01", "1001, 0:02", "59000, 0:59", "59001, 1:00",
        "600000, 10:00", "599999, 10:00", "599000, 9:59", "3600000, 1:00:00", "3599000, 59:59", "7265000, 2:01:05"
    )
    fun `time is written in whole seconds, rounded up`(millis: Long, expected: String) {
        assertThat(GameClock.format(millis)).isEqualTo(expected)
    }

    @ParameterizedTest
    @CsvSource("600000, 1000", "599999, 999", "599001, 1", "599000, 1000", "1, 1")
    fun `the wait ends just when the writing changes`(millis: Long, expected: Long) {
        val wait = GameClock.millisToNextSecond(millis)

        assertThat(wait).isEqualTo(expected)
        assertThat(GameClock.format(millis - wait)).isNotEqualTo(GameClock.format(millis))
        if (wait > 1) assertThat(GameClock.format(millis - wait + 1)).isEqualTo(GameClock.format(millis))
    }
}

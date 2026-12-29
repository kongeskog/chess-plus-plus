package com.mudita.chess.p2p

import kotlin.random.Random

object RoomCode {
    private const val ALPHABET = "23456789ABCDEFGHJKMNPQRSTUVWXYZ"
    private val HEX_64 = Regex("^[0-9a-fA-F]{64}$")

    fun generate(): String = buildString(6) {
        repeat(6) {
            append(ALPHABET[Random.nextInt(ALPHABET.length)])
        }
    }

    fun normalize(input: String): String =
        input.trim()
            .uppercase()
            .filter { it.isLetterOrDigit() }
            .map { ch ->
                when (ch) {
                    'O', '0' -> '0'
                    'I', 'L', '1' -> '1'
                    else -> ch
                }
            }
            .joinToString("")

    fun isValidCode(input: String): Boolean {
        val clean = normalize(input)
        return clean.length == 6 && clean.all { it in ALPHABET }
    }

    fun isValidEndpointId(input: String): Boolean {
        val clean = input.trim().removePrefix("iroh://")
        return HEX_64.matches(clean)
    }

    fun isValidJoinTarget(input: String): Boolean =
        isValidCode(input) || isValidEndpointId(input)

    fun format(code: String): String {
        val clean = normalize(code)
        return if (clean.length == 6) "${clean.substring(0, 3)}-${clean.substring(3)}" else clean
    }
}

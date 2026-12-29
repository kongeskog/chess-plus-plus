package com.mudita.chess.p2p.di

import android.content.Context
import com.mudita.chess.p2p.AndroidMatchKeepAlive
import com.mudita.chess.p2p.OnlineMatchManager
import com.mudita.chess.p2p.SharedPrefsOnlineStore
import org.koin.dsl.module

val p2pModule = module {
    single {
        val context: Context = get()
        OnlineMatchManager(
            keyDirProvider = { OnlineMatchManager.defaultKeyDir(context) },
            dispatchers = get(),
            prefsStore = SharedPrefsOnlineStore(context),
            keepAlive = AndroidMatchKeepAlive(context)
        )
    }
}

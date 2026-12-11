package com.katya.eq

import android.app.Application
import com.katya.eq.service.EqService

class EqApp : Application() {
    override fun onCreate() {
        super.onCreate()
        EqService.createChannel(this)
        EqRuntime.init(this)
        if (EqRuntime.state.value.enabled) EqService.start(this)
    }
}

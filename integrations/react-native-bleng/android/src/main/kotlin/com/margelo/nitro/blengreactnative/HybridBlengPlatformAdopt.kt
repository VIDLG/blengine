package com.margelo.nitro.blengreactnative

import com.margelo.nitro.core.Promise
import dev.bleng_supervisor.SupervisedPlatformAdoption
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch

private val platformAdoptBridgeScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

private fun <T> platformAdoptPromise(bridgeFailure: () -> T, action: suspend () -> T): Promise<T> {
    val promise = Promise<T>()
    platformAdoptBridgeScope.launch {
        val result = try {
            action()
        } catch (_: Throwable) {
            bridgeFailure()
        }
        promise.resolve(result)
    }
    return promise
}

/** One platform-identity resolution; its answer is a peripheral capability, not a link. */
class HybridBlengPlatformAdopt(
    private val adoption: SupervisedPlatformAdoption,
) : HybridBlengPlatformAdoptSpec() {
    override fun wait(timeoutMs: Double): Promise<BlengPlatformAdoptResult> = platformAdoptPromise(
        { BlengPlatformAdoptResult.Second(BlengFailure(BlengAdapterMapping.bridgeFailure())) },
    ) { BlengAdapterMapping.platformAdoptResult(adoption.waitResult(timeoutMs)) }

    override fun cancel(): Promise<BlengReceipt> = platformAdoptPromise(
        { BlengReceipt(BlengAdapterMapping.bridgeFailure(), null) },
    ) { BlengFailureMapping.cancel(adoption.cancelResult()) }
}

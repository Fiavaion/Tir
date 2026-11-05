// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#include "TirBridgeLibrary.h"

#include "Policies/CondensedJsonPrintPolicy.h"
#include "Serialization/JsonSerializer.h"
#include "Serialization/JsonWriter.h"
#include "TirBridgeModule.h"
#include "TirBridgeProtocol.h"
#include "TirBridgeWatcher.h"

static FString ToText(const TSharedPtr<FJsonObject>& Object)
{
	if (!Object.IsValid())
	{
		return FString();
	}
	FString Text;
	const TSharedRef<TJsonWriter<TCHAR, TCondensedJsonPrintPolicy<TCHAR>>> Writer = TJsonWriterFactory<TCHAR, TCondensedJsonPrintPolicy<TCHAR>>::Create(&Text);
	FJsonSerializer::Serialize(Object.ToSharedRef(), Writer);
	return Text;
}

FString UTirBridgeLibrary::ProcessPush(const FString& LayerFolder, bool bForce)
{
	return ToText(FTirBridgeModule::Get().Watcher().ProcessPush(LayerFolder, bForce));
}

FString UTirBridgeLibrary::ProcessPull(const FString& LayerFolder, bool bForce)
{
	return ToText(FTirBridgeModule::Get().Watcher().ProcessPull(LayerFolder, bForce));
}

FString UTirBridgeLibrary::GetBridgeRoot()
{
	return TirBridge::ResolveBridgeRoot();
}

bool UTirBridgeLibrary::IsWatching()
{
	return FTirBridgeModule::IsLoaded() && FTirBridgeModule::Get().Watcher().IsWatching();
}

// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#include "TirBridgeLibrary.h"

#include "Policies/CondensedJsonPrintPolicy.h"
#include "Serialization/JsonSerializer.h"
#include "Serialization/JsonWriter.h"
#include "TirBridgeModule.h"
#include "TirBridgeProtocol.h"
#include "TirBridgeWatcher.h"
#include "Components/InstancedStaticMeshComponent.h"
#include "EngineUtils.h"
#include "PCGComponent.h"
#include "PCGVolume.h"
#include "TirEditorUtil.h"
#include "TirFoliageImporter.h"
#include "TirSplines.h"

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

FString UTirBridgeLibrary::FoliageStatus()
{
	TSharedRef<FJsonObject> Out = MakeShared<FJsonObject>();
	TSharedRef<FJsonObject> Layers = MakeShared<FJsonObject>();
	bool bAny = false;
	if (UWorld* World = TirBridge::EditorWorld())
	{
		for (TActorIterator<APCGVolume> It(World); It; ++It)
		{
			if (!It->Tags.ContainsByPredicate([](const FName& T) { return T.ToString().StartsWith(TEXT("TirFoliage:")); }))
			{
				continue;
			}
			int64 Instances = 0;
			int32 Components = 0;
			TArray<UInstancedStaticMeshComponent*> Isms;
			It->GetComponents<UInstancedStaticMeshComponent>(Isms);
			for (const UInstancedStaticMeshComponent* Ism : Isms)
			{
				Instances += Ism->GetInstanceCount();
				++Components;
			}
			const bool bGenerating = It->PCGComponent && It->PCGComponent->IsGenerating();
			bAny |= bGenerating;
			TSharedRef<FJsonObject> L = MakeShared<FJsonObject>();
			L->SetNumberField(TEXT("instances"), static_cast<double>(Instances));
			L->SetNumberField(TEXT("components"), Components);
			L->SetBoolField(TEXT("generating"), bGenerating);
			Layers->SetObjectField(It->GetActorLabel(), L);
		}
	}
	Out->SetBoolField(TEXT("generating"), bAny);
	Out->SetObjectField(TEXT("layers"), Layers);
	return ToText(Out);
}

int32 UTirBridgeLibrary::RebuildFoliage()
{
	TirBridge::FRunLog Log;
	return FTirPcgFoliageImporter::RebuildAll(Log);
}
FString UTirBridgeLibrary::PullNow()
{
	return ToText(FTirBridgeModule::Get().Watcher().PullNow());
}

void UTirBridgeLibrary::SetUsePythonBridge(bool bUsePython)
{
	FTirBridgeModule::Get().Watcher().SetUsePythonBridge(bUsePython);
}

bool UTirBridgeLibrary::UsesPythonBridge()
{
	return FTirBridgeModule::Get().Watcher().UsesPythonBridge();
}

FString UTirBridgeLibrary::SplineT3dText(const FString& Name)
{
	return TirBridge::SplineT3dText(Name);
}
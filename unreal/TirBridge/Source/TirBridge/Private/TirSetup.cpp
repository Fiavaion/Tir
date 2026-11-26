// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
#include "TirSetup.h"

#include "AssetRegistry/AssetRegistryModule.h"
#include "AssetRegistry/IAssetRegistry.h"
#include "EditorAssetLibrary.h"
#include "Engine/SkinnedAsset.h"
#include "Engine/StaticMesh.h"
#include "GameFramework/Actor.h"
#include "HAL/IConsoleManager.h"
#include "HAL/FileManager.h"
#include "Materials/MaterialInstance.h"
#include "Materials/MaterialInterface.h"
#include "Misc/FileHelper.h"
#include "Misc/Paths.h"
#include "TirBridgeProtocol.h"
#include "TirBridgeSettings.h"
#include "TirEditorUtil.h"
#include "TirFoliageImporter.h"
#include "TirFoliageLayers.h"
#include "UObject/Package.h"

const TCHAR* UTirSetup::ProjectPath = TEXT("/Game/Tir/TirSetup");
const TCHAR* UTirSetup::OverrideTag = TEXT("TirSetup=");

namespace
{
	const TCHAR* OldLayersAsset = TEXT("/Game/Tir/Foliage/TirFoliageLayers");
	/** Tír's own placeholder meshes (SM_TirConifer, SM_TirRock, ...): never copied into a set-up. */
	const TCHAR* PlaceholderPrefix = TEXT("SM_Tir");

	UTirSetup* LoadSetup(const FString& Path)
	{
		return UEditorAssetLibrary::DoesAssetExist(Path) ? Cast<UTirSetup>(UEditorAssetLibrary::LoadAsset(Path)) : nullptr;
	}

	/** A slot that answers for its layer: set (guessed or not) or decided (an empty decided slot is an answer too). */
	const FTirMaterialSlot* SetMaterial(const UTirSetup* Setup, const FString& Layer)
	{
		const FTirMaterialSlot* Slot = Setup ? Setup->Materials.Find(Layer) : nullptr;
		return Slot && (Slot->IsSet() || Slot->bDecided) ? Slot : nullptr;
	}

	const FTirFoliageSlot* SetFoliage(const TMap<FString, FTirFoliageSlot>* Map, const FString& Key)
	{
		const FTirFoliageSlot* Slot = Map ? Map->Find(Key) : nullptr;
		return Slot && (Slot->IsSet() || Slot->bDecided) ? Slot : nullptr;
	}

	/** The kind of a layer an older TirFoliageLayers asset named (defined with the folder search's words below). */
	FString KindOfOldLayer(const FString& Layer);
}

bool FTirFoliageSlot::IsSet() const
{
	return Meshes.ContainsByPredicate([](const FTirFoliageMesh& M) { return !M.Mesh.IsNull(); });
}

FTirFoliageSlot FTirFoliageSlot::ForKind(const FString& Kind)
{
	FTirFoliageSlot Slot;
	if (Kind == TEXT("rocks"))
	{
		Slot.SizeM = FVector2D(1.5, 4.0);
		Slot.SinkM = 0.f;
		Slot.SinkFraction = 0.3f;
		Slot.TiltDeg = 12.f;
	}
	else if (Kind == TEXT("conifer") || Kind == TEXT("broadleaf"))
	{
		Slot.SinkM = 0.25f;
	}
	else
	{
		Slot.SinkM = 0.05f;
	}
	return Slot;
}

UTirSetup::UTirSetup()
{
	SearchFolders.Add(TEXT("/Game/Fab"));
	for (const TCHAR* Layer : {TEXT("Grass"), TEXT("Rock"), TEXT("Snow")})
	{
		Materials.Add(Layer, FTirMaterialSlot());
	}
}

UTirSetup* UTirSetup::FindProject()
{
	return LoadSetup(ProjectPath);
}

UTirSetup* UTirSetup::EnsureProject(bool bSave, TirBridge::FRunLog& Log)
{
	if (UTirSetup* Have = FindProject())
	{
		return Have;
	}
	FString Folder, Name;
	FString(ProjectPath).Split(TEXT("/"), &Folder, &Name, ESearchCase::CaseSensitive, ESearchDir::FromEnd);
	UPackage* Package = CreatePackage(ProjectPath);
	UTirSetup* Setup = NewObject<UTirSetup>(Package, *Name, RF_Public | RF_Standalone | RF_Transactional);
	FAssetRegistryModule::AssetCreated(Setup);
	Log.Add(FString::Printf(TEXT("created %s (choose your materials and meshes there)"), ProjectPath));
	if (const int32 Copied = Setup->MigrateFoliageLayers())
	{
		Log.Add(FString::Printf(TEXT("copied %d foliage mesh choice(s) from %s"), Copied, OldLayersAsset));
	}
	Package->MarkPackageDirty();
	TirBridge::SaveTirAsset(Setup, bSave, Log);
	return Setup;
}

int32 UTirSetup::MigrateFoliageLayers()
{
	const UTirFoliageLayers* Old = UEditorAssetLibrary::DoesAssetExist(OldLayersAsset)
		? Cast<UTirFoliageLayers>(UEditorAssetLibrary::LoadAsset(OldLayersAsset))
		: nullptr;
	if (!Old)
	{
		return 0;
	}
	int32 Copied = 0;
	auto Copy = [&Copied](const TMap<FString, FTirFoliageMeshList>& From, TMap<FString, FTirFoliageSlot>& To, bool bByKind)
	{
		TArray<FString> Keys;
		From.GetKeys(Keys);
		Keys.Sort();
		for (const FString& Key : Keys)
		{
			// A layer entry starts from its kind's ground settings too (trees sink 0.25 m, not the generic 0.05 m).
			FTirFoliageSlot Slot = FTirFoliageSlot::ForKind(bByKind ? Key : KindOfOldLayer(Key));
			for (const FTirFoliageMesh& M : From[Key].Meshes)
			{
				if (!M.Mesh.IsNull() && !M.Mesh.GetAssetName().StartsWith(PlaceholderPrefix, ESearchCase::CaseSensitive))
				{
					Slot.Meshes.Add(M);
				}
			}
			if (!Slot.Meshes.IsEmpty() && !To.Contains(Key))
			{
				To.Add(Key, MoveTemp(Slot));
				++Copied;
			}
		}
	};
	Modify();
	Copy(Old->Kinds, Kinds, true);
	Copy(Old->Layers, Layers, false);
	return Copied;
}

UTirSetup* UTirSetup::FindOverride(const AActor* Landscape)
{
	if (!Landscape)
	{
		return nullptr;
	}
	for (const FName& Tag : Landscape->Tags)
	{
		const FString Text = Tag.ToString();
		if (Text.StartsWith(OverrideTag, ESearchCase::CaseSensitive))
		{
			FString Path = Text.Mid(FCString::Strlen(OverrideTag)).TrimStartAndEnd();
			int32 Dot = INDEX_NONE;
			if (Path.FindChar(TEXT('.'), Dot))
			{
				Path.LeftInline(Dot);
			}
			// Only an asset of this project, never a path the tag could point outside it.
			return Path.StartsWith(TEXT("/Game/"), ESearchCase::CaseSensitive) ? LoadSetup(Path) : nullptr;
		}
	}
	return nullptr;
}

FTirMaterialSlot UTirSetup::ResolveMaterial(const AActor* Landscape, const FString& Layer)
{
	if (const FTirMaterialSlot* Own = SetMaterial(FindOverride(Landscape), Layer))
	{
		return *Own;
	}
	if (const FTirMaterialSlot* Project = SetMaterial(FindProject(), Layer))
	{
		return *Project;
	}
	return FTirMaterialSlot();
}

bool UTirSetup::ResolveFoliage(const AActor* Landscape, const FString& Layer, const FString& Kind, FTirFoliageSlot& Out)
{
	const UTirSetup* Sets[2] = {FindOverride(Landscape), FindProject()};
	for (const bool bByKind : {false, true})
	{
		for (const UTirSetup* S : Sets)
		{
			const FTirFoliageSlot* Slot = S ? SetFoliage(bByKind ? &S->Kinds : &S->Layers, bByKind ? Kind : Layer) : nullptr;
			if (Slot)
			{
				Out = *Slot;
				return true;
			}
		}
	}
	Out = FTirFoliageSlot::ForKind(Kind);
	return false;
}

// ----------------------------------------------------------------------------------------------- the folder search

namespace
{
	/** The slots a search fills, each with the words that send an asset there. */
	struct FSearchSlot
	{
		const TCHAR* Key;
		TArray<const TCHAR*> Words;
		/** Kind slots only: a static mesh only (rocks), or a static mesh or a skinned asset. */
		bool bStaticOnly = false;
	};

	const TArray<FSearchSlot>& SurfaceSlots()
	{
		static const TArray<FSearchSlot> Slots = {
			{TEXT("Grass"), {TEXT("grass"), TEXT("meadow"), TEXT("moss"), TEXT("turf")}},
			{TEXT("Rock"), {TEXT("rock"), TEXT("cliff"), TEXT("stone"), TEXT("granite")}},
			{TEXT("Snow"), {TEXT("snow"), TEXT("ice")}},
		};
		return Slots;
	}

	/** In order: a mesh whose words fit more than one kind goes to the first (a "Pine" beside "Rock" is a tree). */
	const TArray<FSearchSlot>& MeshSlots()
	{
		static const TArray<FSearchSlot> Slots = {
			{TEXT("conifer"), {TEXT("pine"), TEXT("spruce"), TEXT("fir"), TEXT("cypress"), TEXT("larch"), TEXT("cedar"), TEXT("conifer")}},
			{TEXT("broadleaf"), {TEXT("oak"), TEXT("birch"), TEXT("alder"), TEXT("poplar"), TEXT("maple"), TEXT("beech"), TEXT("ash"), TEXT("willow"),
				TEXT("cherry"), TEXT("broadleaf")}},
			{TEXT("shrubs"), {TEXT("shrub"), TEXT("bush")}},
			{TEXT("grass"), {TEXT("fern"), TEXT("grass")}},
			{TEXT("rocks"), {TEXT("rock"), TEXT("boulder"), TEXT("stone")}, true},
		};
		return Slots;
	}

	constexpr int32 MaxGuessedMeshes = 8;

	/**
	 * The words of an asset's package path, lower case: split at every character that is not a letter or digit, between
	 * a lower-case and an upper-case letter, and between letters and digits ("/Game/Fab/Mossy_ForestBoulder01" gives
	 * game, fab, mossy, forest, boulder, 01). Fab and Megascans names are often codes; their folders carry the words.
	 */
	TArray<FString> PathWords(const FString& Path)
	{
		TArray<FString> Out;
		FString Word;
		auto Push = [&]()
		{
			if (!Word.IsEmpty())
			{
				Out.Add(Word.ToLower());
				Word.Reset();
			}
		};
		auto Alpha = [](TCHAR C) { return (C >= 'a' && C <= 'z') || (C >= 'A' && C <= 'Z'); };
		auto Digit = [](TCHAR C) { return C >= '0' && C <= '9'; };
		auto Lower = [](TCHAR C) { return C >= 'a' && C <= 'z'; };
		auto Upper = [](TCHAR C) { return C >= 'A' && C <= 'Z'; };
		TCHAR Prev = 0;
		for (const TCHAR C : Path)
		{
			if (!Alpha(C) && !Digit(C))
			{
				Push();
			}
			else
			{
				if ((Alpha(C) && Digit(Prev)) || (Digit(C) && Alpha(Prev)) || (Upper(C) && Lower(Prev)))
				{
					Push();
				}
				Word.AppendChar(C);
			}
			Prev = C;
		}
		Push();
		return Out;
	}

	/**
	 * A word list holds a keyword: the word itself or its plural, or (keywords of four letters or more) a word that
	 * starts with it ("rocky", "snowfield"). Whole words keep "ash" out of "splash" and "ice" out of "device".
	 */
	bool HasWord(const TArray<FString>& Words, const TArray<const TCHAR*>& Keys)
	{
		for (const FString& W : Words)
		{
			for (const TCHAR* K : Keys)
			{
				const FString Key(K);
				if (W == Key || W == Key + TEXT("s") || W == Key + TEXT("es") || (Key.Len() >= 4 && W.StartsWith(Key, ESearchCase::CaseSensitive)))
				{
					return true;
				}
			}
		}
		return false;
	}

	/** Asset Registry entries of `Classes` (and their subclasses) under `Folders`, Tír's own /Game/Tir left out, by path. */
	TArray<FAssetData> FindAssets(const TArray<FString>& Folders, const TArray<FTopLevelAssetPath>& Classes)
	{
		IAssetRegistry& Registry = IAssetRegistry::GetChecked();
		FARFilter Filter;
		for (const FString& F : Folders)
		{
			Filter.PackagePaths.Add(FName(*F));
		}
		Filter.bRecursivePaths = true;
		Filter.ClassPaths = Classes;
		Filter.bRecursiveClasses = true;
		TArray<FAssetData> Found;
		Registry.GetAssets(Filter, Found);
		Found.RemoveAll([](const FAssetData& A) { return A.PackageName.ToString().StartsWith(TEXT("/Game/Tir/"), ESearchCase::IgnoreCase); });
		Found.Sort([](const FAssetData& A, const FAssetData& B) { return A.GetSoftObjectPath().ToString() < B.GetSoftObjectPath().ToString(); });
		return Found;
	}

	bool IsClass(const FAssetData& A, const UClass* Base)
	{
		const UClass* C = FindObject<UClass>(A.AssetClassPath);
		return C && C->IsChildOf(Base);
	}

	bool IsSkinned(const TSoftObjectPtr<UObject>& Mesh)
	{
		if (Mesh.IsNull())
		{
			return false;
		}
		if (const UObject* Loaded = Mesh.Get())
		{
			return Loaded->IsA<USkinnedAsset>();
		}
		const FAssetData A = IAssetRegistry::GetChecked().GetAssetByObjectPath(Mesh.ToSoftObjectPath());
		return A.IsValid() && IsClass(A, USkinnedAsset::StaticClass());
	}

	/**
	 * The kind of a layer an older TirFoliageLayers asset named: the kind its foliage points (from an earlier push) say,
	 * else conifer or broadleaf when its name says so ("Conifers", "Pines", "Broadleaves", "Oaks"), else "" (the
	 * generic ground settings).
	 */
	FString KindOfOldLayer(const FString& Layer)
	{
		const TCHAR* FoliagePointsDir = TEXT("/Game/Tir/Foliage/Points");
		const TArray<FString> Paths = UEditorAssetLibrary::DoesDirectoryExist(FoliagePointsDir) ? UEditorAssetLibrary::ListAssets(FoliagePointsDir, false, false)
																								: TArray<FString>();
		for (const FString& Path : Paths)
		{
			const UTirFoliagePoints* P = Cast<UTirFoliagePoints>(UEditorAssetLibrary::LoadAsset(Path));
			if (P && P->LayerName == Layer && !P->Kind.IsEmpty())
			{
				return P->Kind;
			}
		}
		const TArray<FString> Words = PathWords(Layer);
		for (const FSearchSlot& S : MeshSlots())
		{
			const FString Kind(S.Key);
			if ((Kind == TEXT("conifer") || Kind == TEXT("broadleaf")) && HasWord(Words, S.Words))
			{
				return Kind;
			}
		}
		return HasWord(Words, {TEXT("broadleaves")}) ? FString(TEXT("broadleaf")) : FString();
	}
}

bool UTirSetup::HasAnySlotSet() const
{
	for (const TPair<FString, FTirMaterialSlot>& P : Materials)
	{
		if (P.Value.IsSet() || P.Value.bDecided)
		{
			return true;
		}
	}
	for (const TMap<FString, FTirFoliageSlot>* Map : {&Layers, &Kinds})
	{
		for (const TPair<FString, FTirFoliageSlot>& P : *Map)
		{
			if (P.Value.IsSet() || P.Value.bDecided)
			{
				return true;
			}
		}
	}
	return false;
}

bool UTirSetup::HasSkinnedAsset() const
{
	for (const TMap<FString, FTirFoliageSlot>* Map : {&Layers, &Kinds})
	{
		for (const TPair<FString, FTirFoliageSlot>& P : *Map)
		{
			for (const FTirFoliageMesh& M : P.Value.Meshes)
			{
				if (IsSkinned(M.Mesh))
				{
					return true;
				}
			}
		}
	}
	return false;
}

TArray<FString> UTirSetup::SearchFolderGuesses(TirBridge::FRunLog& Log)
{
	TArray<FString> Folders;
	for (FString F : SearchFolders)
	{
		F.TrimStartAndEndInline();
		while (F.Len() > 1 && F.EndsWith(TEXT("/")))
		{
			F.LeftChopInline(1);
		}
		if (F.StartsWith(TEXT("/")) && !F.Contains(TEXT("..")))
		{
			Folders.AddUnique(F);
		}
	}
	TArray<FString> Changed;
	if (Folders.IsEmpty())
	{
		Log.Add(TEXT("set-up search: no search folders"));
		return Changed;
	}
	IAssetRegistry& Registry = IAssetRegistry::GetChecked();
	if (Registry.IsLoadingAssets())
	{
		Registry.ScanPathsSynchronous(Folders, false);
	}
	Modify();

	// Surfaces: material instances under a /Surfaces/ folder or named by a slot's words. A slot takes the first by path
	// that fits only it, else the first that fits it at all ("Snowy_Rock" is a rock only when no plain rock is found).
	const TArray<FAssetData> Instances = FindAssets(Folders, {UMaterialInstance::StaticClass()->GetClassPathName()});
	TArray<TArray<FString>> InstanceWords;
	for (const FAssetData& A : Instances)
	{
		InstanceWords.Add(PathWords(A.PackageName.ToString()));
	}
	int32 Surfaces = 0;
	for (const FSearchSlot& S : SurfaceSlots())
	{
		FTirMaterialSlot& Slot = Materials.FindOrAdd(S.Key);
		if (Slot.IsDecided() && !Slot.bGuess)
		{
			continue;
		}
		int32 Best = INDEX_NONE;
		bool bBestOnly = false;
		for (int32 I = 0; I < Instances.Num() && !bBestOnly; ++I)
		{
			const bool bSurface = Instances[I].PackageName.ToString().Contains(TEXT("/Surfaces/"), ESearchCase::IgnoreCase);
			if (!HasWord(InstanceWords[I], S.Words) || !(bSurface || HasWord(PathWords(Instances[I].AssetName.ToString()), S.Words)))
			{
				continue;
			}
			int32 Fits = 0;
			for (const FSearchSlot& Other : SurfaceSlots())
			{
				Fits += HasWord(InstanceWords[I], Other.Words) ? 1 : 0;
			}
			if (Best == INDEX_NONE || Fits == 1)
			{
				Best = I;
				bBestOnly = Fits == 1;
			}
		}
		if (Best == INDEX_NONE)
		{
			continue;
		}
		++Surfaces;
		const FSoftObjectPath Path = Instances[Best].GetSoftObjectPath();
		if (Slot.Material.ToSoftObjectPath() != Path || !Slot.bGuess)
		{
			Slot.Material = TSoftObjectPtr<UMaterialInterface>(Path);
			Slot.bGuess = true;
			Slot.bDecided = false;
			Changed.Add(S.Key);
		}
		Log.Add(FString::Printf(TEXT("set-up search: %s material guessed: %s"), S.Key, *Path.ToString()));
	}

	// Meshes: static meshes and skinned assets, each to the first kind its words fit.
	const TArray<FAssetData> Meshes = FindAssets(Folders, {UStaticMesh::StaticClass()->GetClassPathName(), USkinnedAsset::StaticClass()->GetClassPathName()});
	TMap<FString, TArray<FSoftObjectPath>> ByKind;
	for (const FAssetData& A : Meshes)
	{
		const TArray<FString> Words = PathWords(A.PackageName.ToString());
		const bool bStatic = IsClass(A, UStaticMesh::StaticClass());
		for (const FSearchSlot& S : MeshSlots())
		{
			if (HasWord(Words, S.Words))
			{
				if (!S.bStaticOnly || bStatic)
				{
					TArray<FSoftObjectPath>& List = ByKind.FindOrAdd(S.Key);
					if (List.Num() < MaxGuessedMeshes)
					{
						List.Add(A.GetSoftObjectPath());
					}
				}
				break;
			}
		}
	}
	int32 MeshCount = 0;
	for (const FSearchSlot& S : MeshSlots())
	{
		const TArray<FSoftObjectPath>* Found = ByKind.Find(S.Key);
		if (!Found)
		{
			continue;
		}
		FTirFoliageSlot* Slot = Kinds.Find(S.Key);
		if (Slot && Slot->IsDecided() && !Slot->bGuess)
		{
			continue;
		}
		if (!Slot)
		{
			Slot = &Kinds.Add(S.Key, FTirFoliageSlot::ForKind(S.Key));
		}
		TArray<FTirFoliageMesh> Guessed;
		for (const FSoftObjectPath& P : *Found)
		{
			FTirFoliageMesh M;
			M.Mesh = TSoftObjectPtr<UObject>(P);
			Guessed.Add(M);
		}
		MeshCount += Guessed.Num();
		bool bSame = Slot->bGuess && Slot->Meshes.Num() == Guessed.Num();
		for (int32 I = 0; bSame && I < Guessed.Num(); ++I)
		{
			bSame = Slot->Meshes[I].Mesh == Guessed[I].Mesh && Slot->Meshes[I].Weight == 1;
		}
		if (!bSame)
		{
			Slot->Meshes = MoveTemp(Guessed);
			Slot->bGuess = true;
			Slot->bDecided = false;
			Changed.Add(FString(TEXT("kind ")) + S.Key);
		}
		Log.Add(FString::Printf(TEXT("set-up search: kind %s meshes guessed: %d (first %s)"), S.Key, Found->Num(), *(*Found)[0].ToString()));
	}
	const FString Which = Changed.IsEmpty() ? FString() : TEXT(": ") + FString::Join(Changed, TEXT(", "));
	Log.Add(FString::Printf(TEXT("set-up search in %s: %d surface(s) and %d mesh(es) guessed, %d slot(s) changed%s"), *FString::Join(Folders, TEXT(", ")),
		Surfaces, MeshCount, Changed.Num(), *Which));
	if (!Changed.IsEmpty())
	{
		MarkPackageDirty();
	}
	return Changed;
}

UTirSetup* UTirSetup::Active(const AActor* Landscape, bool bSave, TirBridge::FRunLog& Log)
{
	if (UTirSetup* Own = FindOverride(Landscape))
	{
		return Own;
	}
	return EnsureProject(bSave, Log);
}

void UTirSetup::SaveSetup(UTirSetup* Setup, TirBridge::FRunLog& Log)
{
	if (Setup)
	{
		Setup->MarkPackageDirty();
		TirBridge::SaveTirAsset(Setup, GetDefault<UTirBridgeSettings>()->bSaveAssets, Log);
	}
}

#if WITH_EDITOR
namespace
{
	/** The same choice, the Decided mark left aside. */
	bool SameChoice(const FTirMaterialSlot& A, const FTirMaterialSlot& B)
	{
		return A.Material == B.Material && A.bGuess == B.bGuess;
	}

	bool SameChoice(const FTirFoliageSlot& A, const FTirFoliageSlot& B)
	{
		if (A.bGuess != B.bGuess || A.SizeM != B.SizeM || A.SinkM != B.SinkM || A.SinkFraction != B.SinkFraction || A.TiltDeg != B.TiltDeg
			|| A.Meshes.Num() != B.Meshes.Num())
		{
			return false;
		}
		for (int32 I = 0; I < A.Meshes.Num(); ++I)
		{
			if (A.Meshes[I].Mesh != B.Meshes[I].Mesh || A.Meshes[I].Weight != B.Meshes[I].Weight)
			{
				return false;
			}
		}
		return true;
	}

	/**
	 * Slots whose choice changed since `Before` become decided; a slot whose Decided box was the edit keeps it. A slot
	 * added empty (no material or meshes yet) is not a decision.
	 */
	template <typename SlotType>
	void MarkEdited(TMap<FString, SlotType>& Now, const TMap<FString, SlotType>& Before)
	{
		for (TPair<FString, SlotType>& P : Now)
		{
			const SlotType* Was = Before.Find(P.Key);
			if (Was ? (Was->bDecided == P.Value.bDecided && !SameChoice(*Was, P.Value)) : (P.Value.IsSet() || P.Value.bGuess))
			{
				P.Value.bDecided = true;
			}
		}
	}
}

void UTirSetup::PreEditChange(FProperty* PropertyAboutToChange)
{
	Super::PreEditChange(PropertyAboutToChange);
	MaterialsBeforeEdit = Materials;
	LayersBeforeEdit = Layers;
	KindsBeforeEdit = Kinds;
	bHaveBeforeEdit = true;
}

void UTirSetup::PostEditChangeProperty(FPropertyChangedEvent& Event)
{
	Super::PostEditChangeProperty(Event);
	const FTirFoliageSlot Blank;
	for (TPair<FString, FTirFoliageSlot>& P : Kinds)
	{
		FTirFoliageSlot& S = P.Value;
		if (S.Meshes.IsEmpty() && !S.bGuess && S.SizeM == Blank.SizeM && S.SinkM == Blank.SinkM && S.SinkFraction == Blank.SinkFraction
			&& S.TiltDeg == Blank.TiltDeg)
		{
			const FTirFoliageSlot K = FTirFoliageSlot::ForKind(P.Key.TrimStartAndEnd().ToLower());
			S.SizeM = K.SizeM;
			S.SinkM = K.SinkM;
			S.SinkFraction = K.SinkFraction;
			S.TiltDeg = K.TiltDeg;
		}
	}
	if (bHaveBeforeEdit)
	{
		MarkEdited(Materials, MaterialsBeforeEdit);
		MarkEdited(Layers, LayersBeforeEdit);
		MarkEdited(Kinds, KindsBeforeEdit);
	}
}
#endif

// ----------------------------------------------------------------------------------------------- project settings

namespace
{
	const TCHAR* RendererSection = TEXT("/Script/Engine.RendererSettings");
	const TCHAR* WindowsSection = TEXT("/Script/WindowsTargetPlatform.WindowsTargetSettings");
	const TCHAR* ShaderFormats = TEXT("D3D12TargetedShaderFormats");

	FString ProjectEngineIni()
	{
		return FPaths::ConvertRelativePathToFull(FPaths::Combine(FPaths::ProjectConfigDir(), TEXT("DefaultEngine.ini")));
	}

	/** The section a trimmed "[Section]" line opens, or "" when the line is not a section header. */
	FString SectionOf(const FString& Trimmed)
	{
		return Trimmed.StartsWith(TEXT("[")) && Trimmed.EndsWith(TEXT("]")) ? Trimmed.Mid(1, Trimmed.Len() - 2) : FString();
	}

	/** An ini line's prefix (+ - ! . or none), key and value; false for a comment, header or blank line. */
	bool ParseLine(const FString& Line, TCHAR& Op, FString& Key, FString& Value)
	{
		FString T = Line.TrimStartAndEnd();
		if (T.IsEmpty() || T[0] == TEXT(';') || T[0] == TEXT('#') || T[0] == TEXT('['))
		{
			return false;
		}
		Op = 0;
		if (T[0] == TEXT('+') || T[0] == TEXT('-') || T[0] == TEXT('!') || T[0] == TEXT('.'))
		{
			Op = T[0];
			T.RightChopInline(1);
		}
		if (!T.Split(TEXT("="), &Key, &Value))
		{
			Key = T;
			Value.Reset();
		}
		Key.TrimStartAndEndInline();
		Value.TrimStartAndEndInline();
		return !Key.IsEmpty();
	}

	/** The lines of `Section` (every occurrence of it) as indices into `Lines`. */
	TArray<int32> SectionLines(const TArray<FString>& Lines, const TCHAR* Section)
	{
		TArray<int32> Out;
		bool bIn = false;
		for (int32 I = 0; I < Lines.Num(); ++I)
		{
			const FString S = SectionOf(Lines[I].TrimStartAndEnd());
			if (!S.IsEmpty())
			{
				bIn = S == Section;
				continue;
			}
			if (bIn)
			{
				Out.Add(I);
			}
		}
		return Out;
	}

	/** The last plain value of a key in a section, or "". */
	FString LastValue(const TArray<FString>& Lines, const TCHAR* Section, const TCHAR* Key)
	{
		FString Out;
		for (const int32 I : SectionLines(Lines, Section))
		{
			TCHAR Op;
			FString K, V;
			if (ParseLine(Lines[I], Op, K, V) && Op == 0 && K == Key)
			{
				Out = V;
			}
		}
		return Out;
	}

	/** The shader formats the project targets: the engine's PCD3D_SM5 (BaseEngine.ini) with the project's lines applied. */
	TArray<FString> TargetedFormats(const TArray<FString>& Lines)
	{
		TArray<FString> Formats = {TEXT("PCD3D_SM5")};
		for (const int32 I : SectionLines(Lines, WindowsSection))
		{
			TCHAR Op;
			FString K, V;
			if (!ParseLine(Lines[I], Op, K, V) || K != ShaderFormats)
			{
				continue;
			}
			if (Op == TEXT('!'))
			{
				Formats.Reset();
			}
			else if (Op == TEXT('-'))
			{
				Formats.Remove(V);
			}
			else
			{
				Formats.AddUnique(V);
			}
		}
		return Formats;
	}

	bool IsTrue(const FString& V)
	{
		return V.Equals(TEXT("true"), ESearchCase::IgnoreCase) || V == TEXT("1");
	}

	FTirProjectSettingsStatus StatusOf(const TArray<FString>& Lines)
	{
		FTirProjectSettingsStatus S;
		S.bNaniteFoliage = IsTrue(LastValue(Lines, RendererSection, TEXT("r.Nanite.Foliage")));
		// DefaultGraphicsRHI_Default (or no line: the engine's own config has none) picks DirectX 12 on Windows 10 and later.
		const FString Rhi = LastValue(Lines, WindowsSection, TEXT("DefaultGraphicsRHI"));
		S.bDx12ByDefault = Rhi.IsEmpty() || Rhi == TEXT("DefaultGraphicsRHI_Default");
		S.bDx12 = Rhi == TEXT("DefaultGraphicsRHI_DX12") || S.bDx12ByDefault;
		S.bSm6 = TargetedFormats(Lines).Contains(TEXT("PCD3D_SM6"));
		return S;
	}

	/** The file's lines (none for a missing file) and whether it ends lines with CR LF. */
	bool ReadLines(const FString& Path, TArray<FString>& Lines, bool& bCrLf)
	{
		Lines.Reset();
		bCrLf = true;
		if (!IFileManager::Get().FileExists(*Path))
		{
			return true;
		}
		FString Text;
		if (!FFileHelper::LoadFileToString(Text, *Path))
		{
			return false;
		}
		bCrLf = Text.Contains(TEXT("\r\n")) || !Text.Contains(TEXT("\n"));
		Text.ReplaceInline(TEXT("\r\n"), TEXT("\n"));
		Text.ParseIntoArray(Lines, TEXT("\n"), false);
		// A final newline leaves an empty last item: dropped here, written back by the join.
		if (!Lines.IsEmpty() && Lines.Last().IsEmpty())
		{
			Lines.Pop();
		}
		return true;
	}

	/**
	 * Insert `Line` at the end of `Section` (after its last non-blank line, in its last occurrence), adding the section
	 * when missing. Unreal applies a section's lines in order, so a +/- line added here comes after every one there.
	 */
	void AddToSection(TArray<FString>& Lines, const TCHAR* Section, const FString& Line)
	{
		int32 At = INDEX_NONE;
		for (const int32 I : SectionLines(Lines, Section))
		{
			if (!Lines[I].TrimStartAndEnd().IsEmpty())
			{
				At = I;
			}
		}
		for (int32 I = 0; At == INDEX_NONE && I < Lines.Num(); ++I)
		{
			// A section that is there but empty: right after its header.
			if (SectionOf(Lines[I].TrimStartAndEnd()) == Section)
			{
				At = I;
			}
		}
		if (At == INDEX_NONE)
		{
			if (!Lines.IsEmpty() && !Lines.Last().TrimStartAndEnd().IsEmpty())
			{
				Lines.Add(FString());
			}
			Lines.Add(FString::Printf(TEXT("[%s]"), Section));
			Lines.Add(Line);
			return;
		}
		Lines.Insert(Line, At + 1);
	}

	/**
	 * Set `Key=Value` in `Section`: only the key's last plain line there changes (the last one wins, and earlier ones
	 * are the student's to keep), or the line is added. No line is removed.
	 */
	void SetKey(TArray<FString>& Lines, const TCHAR* Section, const TCHAR* Key, const FString& Value)
	{
		const FString Line = FString::Printf(TEXT("%s=%s"), Key, *Value);
		int32 Last = INDEX_NONE;
		for (const int32 I : SectionLines(Lines, Section))
		{
			TCHAR Op;
			FString K, V;
			if (ParseLine(Lines[I], Op, K, V) && Op == 0 && K == Key)
			{
				Last = I;
			}
		}
		if (Last == INDEX_NONE)
		{
			AddToSection(Lines, Section, Line);
			return;
		}
		Lines[Last] = Line;
	}
}

FTirProjectSettingsStatus FTirProjectSettingsStatus::Check()
{
	const FString Path = ProjectEngineIni();
	TArray<FString> Lines;
	bool bCrLf = true;
	ReadLines(Path, Lines, bCrLf);
	FTirProjectSettingsStatus S = StatusOf(Lines);
	S.File = Path;
	if (const IConsoleVariable* Var = IConsoleManager::Get().FindConsoleVariable(TEXT("r.Nanite.Foliage")))
	{
		S.bNaniteFoliageRunning = Var->GetInt() != 0;
	}
	return S;
}

bool FTirProjectSettingsStatus::Fix(TArray<FString>& OutChanged, FString& OutError)
{
	OutChanged.Reset();
	const FString Path = ProjectEngineIni();
	TArray<FString> Lines;
	bool bCrLf = true;
	if (!ReadLines(Path, Lines, bCrLf))
	{
		OutError = FString::Printf(TEXT("%s could not be read"), *Path);
		return false;
	}
	const FTirProjectSettingsStatus Have = StatusOf(Lines);
	if (!Have.bNaniteFoliage)
	{
		SetKey(Lines, RendererSection, TEXT("r.Nanite.Foliage"), TEXT("True"));
		OutChanged.Add(TEXT("r.Nanite.Foliage=True"));
	}
	if (!Have.bDx12)
	{
		SetKey(Lines, WindowsSection, TEXT("DefaultGraphicsRHI"), TEXT("DefaultGraphicsRHI_DX12"));
		OutChanged.Add(TEXT("DefaultGraphicsRHI=DefaultGraphicsRHI_DX12"));
	}
	if (!Have.bSm6)
	{
		// SM5 off and SM6 on, as Unreal's project settings write them, after the section's lines: a "!" (clear) or
		// "-...=PCD3D_SM6" line before them is overridden, not removed.
		const FString Sm5Off = FString::Printf(TEXT("-%s=PCD3D_SM5"), ShaderFormats);
		const FString Sm6On = FString::Printf(TEXT("+%s=PCD3D_SM6"), ShaderFormats);
		if (TargetedFormats(Lines).Contains(TEXT("PCD3D_SM5")))
		{
			AddToSection(Lines, WindowsSection, Sm5Off);
			OutChanged.Add(Sm5Off);
		}
		AddToSection(Lines, WindowsSection, Sm6On);
		OutChanged.Add(Sm6On);
	}
	if (OutChanged.IsEmpty())
	{
		return true;
	}
	const FString Eol = bCrLf ? TEXT("\r\n") : TEXT("\n");
	const FString Text = FString::Join(Lines, *Eol) + Eol;
	IFileManager::Get().MakeDirectory(*FPaths::GetPath(Path), true);
	if (!FFileHelper::SaveStringToFile(Text, *Path, FFileHelper::EEncodingOptions::ForceUTF8WithoutBOM))
	{
		OutError = FString::Printf(TEXT("%s could not be written (is it read-only?)"), *Path);
		OutChanged.Reset();
		return false;
	}
	return true;
}

import '../../bindings/bindings.dart';

void sfxPlay(String path, {int? seqId}) {
  SfxPlayRequest(
    path: path,
    seqId: seqId != null ? Uint64.fromBigInt(BigInt.from(seqId)) : null,
  ).sendSignalToRust();
}

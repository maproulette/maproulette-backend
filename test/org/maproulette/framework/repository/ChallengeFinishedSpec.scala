package org.maproulette.framework.repository

import anorm._
import anorm.SqlParser._
import org.joda.time.DateTime
import org.maproulette.framework.model.{Challenge, Task, User}
import org.maproulette.framework.util.FrameworkHelper
import play.api.Application
import play.api.db.Database
import play.api.libs.json.Json

class ChallengeFinishedSpec(implicit val application: Application) extends FrameworkHelper {
  val db: Database = this.application.injector.instanceOf(classOf[Database])

  override implicit val projectTestName: String = "ChallengeFinishedSpecProject"

  private def setTaskStatuses(challenge: Challenge, status: Int): Unit =
    db.withConnection { implicit c =>
      SQL"UPDATE tasks SET status = $status WHERE parent_id = ${challenge.id}".executeUpdate()
    }

  private def completedAt(challenge: Challenge): Option[DateTime] =
    db.withConnection { implicit c =>
      SQL"SELECT completed_at FROM challenges WHERE id = ${challenge.id}"
        .as(get[Option[DateTime]]("completed_at").single)
    }

  "ChallengeDAL.updateFinishedStatus" should {
    "record each completion, and post no comment" in {
      val challenge = this.createChallengeStructure("FinishedTwice", this.defaultProject.id, 1)
      this.setTaskStatuses(challenge, Task.STATUS_FIXED)
      this.challengeDAL.updateFinishedStatus()(challenge.id)

      val first = this.completedAt(challenge)
      first must not be None
      db.withConnection { implicit c =>
        SQL"SELECT count(*) FROM challenge_comments WHERE challenge_id = ${challenge.id}"
          .as(int(1).single) mustEqual 0
      }

      // a rebuild reopens it, and a mapper finishes it again
      this.challengeDAL
        .update(Json.obj("status" -> Challenge.STATUS_READY), User.superUser)(challenge.id)
      this.setTaskStatuses(challenge, Task.STATUS_CREATED)
      this.setTaskStatuses(challenge, Task.STATUS_FIXED)
      this.challengeDAL.updateFinishedStatus()(challenge.id)

      this.challengeDAL.retrieveById(challenge.id).get.status mustEqual
        Some(Challenge.STATUS_FINISHED)
      this.completedAt(challenge).get.isAfter(first.get) mustEqual true
    }
  }
}
